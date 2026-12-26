use super::{VnDrawTexture, VnDrawingState, VnPaintedDrawing, record};
use crate::support::collections::FxHashMap;
use etagere::{AllocId, AllocatorOptions, BucketedAtlasAllocator, size2};
use parking_lot::{Mutex, MutexGuard};
use std::{
    borrow::Cow,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// The size of an image and its halves, down to a 32nd.
const LEVELS: u32 = 6;
/// Images start at a whole texel of every level.
const ALIGN: u32 = 1 << (LEVELS - 1);
/// The largest side of an image.
pub const VN_IMAGE_SIDE: u32 = 8192;
/// The sides of the first pages images share, and of all later ones.
const PAGE_SIDES: [u32; 3] = [512, 1024, 2048];
/// Images with a longer side have a page of their own.
const SHARED_SIDE: u32 = 1024;
/// The pixels copied to the GPU for one frame; an image larger than that is copied alone.
const FRAME_BYTES: u64 = 4 << 20;
/// Changes of an image that are kept apart. A copy that is further behind gets all of it.
const MAX_CHANGES: usize = 16;

/// Counts what happened to images that frames have to follow.
static CHANGES: AtomicU64 = AtomicU64::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Another number after an image was changed, released or dropped.
pub fn vn_image_changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

fn note_change() {
    CHANGES.fetch_add(1, Ordering::Release);
}

/// An image for [`super::VnPartPaint::picture`], usable from any thread. Its pixels stay in memory,
/// for a GPU that is lost and for other windows.
pub struct VnImage {
    id: u64,
    size: [u32; 2],
    released: AtomicBool,
    version: AtomicU64,
    content: Mutex<Content>,
}

struct Content {
    /// RGBA with premultiplied alpha.
    pixels: Vec<u8>,
    /// What changed, with the version that brought it.
    changes: Vec<(u64, [u32; 4])>,
}

impl std::fmt::Debug for VnImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VnImage")
            .field("id", &self.id)
            .field("size", &self.size)
            .finish()
    }
}

impl Drop for VnImage {
    fn drop(&mut self) {
        note_change();
    }
}

fn premultiply(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
}

impl VnImage {
    /// `pixels` is RGBA with straight alpha, `size[0] * size[1] * 4` bytes; neither side is 0.
    pub fn new(size: [u32; 2], mut pixels: Vec<u8>) -> Arc<Self> {
        debug_assert_eq!(pixels.len(), byte_len(size));
        premultiply(&mut pixels);
        Arc::new(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            size,
            released: AtomicBool::new(false),
            version: AtomicU64::new(1),
            content: Mutex::new(Content {
                pixels,
                changes: Vec::new(),
            }),
        })
    }

    #[allow(missing_docs)]
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Replaces all pixels.
    pub fn replace(&self, mut pixels: Vec<u8>) {
        debug_assert_eq!(pixels.len(), byte_len(self.size));
        premultiply(&mut pixels);
        self.change([0, 0, self.size[0], self.size[1]], |own| *own = pixels);
    }

    /// Replaces the pixels of `rect` (origin, then size), which lies within the image.
    pub fn write(&self, rect: [u32; 4], pixels: &[u8]) {
        let [x, y, width, height] = rect;
        debug_assert_eq!(pixels.len(), byte_len([width, height]));
        let stride = self.size[0] as usize * 4;
        let row = width as usize * 4;
        self.change(rect, |own| {
            for (line, from) in pixels.chunks_exact(row).enumerate() {
                let at = (y as usize + line) * stride + x as usize * 4;
                let to = &mut own[at..at + row];
                to.copy_from_slice(from);
                premultiply(to);
            }
        });
    }

    fn change(&self, rect: [u32; 4], write: impl FnOnce(&mut Vec<u8>)) {
        let mut content = self.content.lock();
        if self.is_released() {
            return;
        }
        write(&mut content.pixels);
        let version = self.version.load(Ordering::Relaxed) + 1;
        if content.changes.len() == MAX_CHANGES {
            content.changes.remove(0);
        }
        content.changes.push((version, rect));
        self.version.store(version, Ordering::Release);
        drop(content);
        note_change();
    }

    /// Gives its memory back. It shows nothing from the next frame on.
    pub fn release(&self) {
        let mut content = self.content.lock();
        self.released.store(true, Ordering::Release);
        *content = Content {
            pixels: Vec::new(),
            changes: Vec::new(),
        };
        drop(content);
        note_change();
    }

    #[allow(missing_docs)]
    pub fn is_released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }
}

fn byte_len(size: [u32; 2]) -> usize {
    size[0] as usize * size[1] as usize * 4
}

/// Where a renderer finds an image: the page, and the origin in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub page: u64,
    pub origin: [u32; 2],
}

/// A picture record in the data of a part and the item that shows it.
#[derive(Clone, Debug)]
pub(super) struct PictureUse {
    pub slot: u32,
    pub record: u32,
    pub image: Arc<VnImage>,
    /// Where the record says it is.
    pub shown: Option<Place>,
}

impl PictureUse {
    pub fn texture(&self) -> Option<VnDrawTexture> {
        self.shown.map(|place| VnDrawTexture::Page(place.page))
    }
}

struct Page {
    id: u64,
    side: [u32; 2],
    /// Others may come to the image it was made for.
    shared: bool,
    allocator: BucketedAtlasAllocator,
}

impl Page {
    fn new(side: [u32; 2], shared: bool) -> Self {
        let options = AllocatorOptions {
            alignment: size2(ALIGN as i32, ALIGN as i32),
            ..Default::default()
        };
        let size = size2(side[0] as i32, side[1] as i32);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            side,
            shared,
            allocator: BucketedAtlasAllocator::with_options(size, &options),
        }
    }

    fn area(&self) -> u64 {
        u64::from(self.side[0]) * u64::from(self.side[1])
    }

    fn used(&self) -> u64 {
        self.allocator.allocated_space() as u64
    }
}

struct Tile {
    image: Weak<VnImage>,
    alloc: AllocId,
    place: Place,
    /// The version of the image the texture has, 0 for none.
    synced: u64,
}

/// A page as a renderer makes it: a texture of RGBA with premultiplied alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct VnImagePage {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
}

/// Rows of pixels to copy into a page.
#[derive(Clone, Copy, Debug)]
#[allow(missing_docs)]
pub struct VnImageRows<'a> {
    pub page: u64,
    pub level: u32,
    /// Origin and size in texels of the level.
    pub rect: [u32; 4],
    /// The bytes from the first texel on, with `pitch` bytes from one row to the next.
    pub bytes: &'a [u8],
    pub pitch: u32,
}

/// Which textures hold the images of one window's drawings, and what has to be copied into them.
#[derive(Default)]
pub struct VnImagePages {
    pages: Vec<Page>,
    tiles: FxHashMap<u64, Tile>,
    max_side: u32,
    /// The images to copy for the next frame, with the version their texture had.
    queue: Vec<(Weak<VnImage>, u64)>,
    queued: u64,
    /// Images are left for a later frame.
    waiting: bool,
    /// Another number whenever an image lies elsewhere or came to its place.
    moves: u64,
    changes: u64,
    epoch: u64,
}

impl std::fmt::Debug for VnImagePages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VnImagePages")
            .field("pages", &self.pages.len())
            .field("images", &self.tiles.len())
            .finish()
    }
}

impl VnImagePages {
    /// Pages for a GPU with textures of up to `max_texture_size` texels a side.
    pub fn new(max_texture_size: u32) -> Self {
        Self {
            max_side: max_texture_size,
            ..Default::default()
        }
    }

    /// The textures there are to be; a renderer drops any other.
    pub fn pages(&self) -> impl Iterator<Item = VnImagePage> {
        self.pages.iter().map(|page| VnImagePage {
            id: page.id,
            width: page.side[0],
            height: page.side[1],
            levels: LEVELS,
        })
    }

    /// The bytes of the textures.
    pub fn bytes(&self) -> u64 {
        let texels = |page: VnImagePage| {
            let level = |l: u32| u64::from(page.width >> l) * u64::from(page.height >> l);
            (0..page.levels).map(level).sum::<u64>()
        };
        self.pages().map(texels).sum::<u64>() * 4
    }

    /// Takes the room of images that were dropped or released.
    pub fn purge(&mut self) {
        let changes = vn_image_changes();
        if std::mem::replace(&mut self.changes, changes) == changes {
            return;
        }
        let gone: Vec<u64> = (self.tiles.iter())
            .filter(|(_, tile)| {
                let image = tile.image.upgrade();
                image.is_none_or(|image| image.is_released())
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            self.remove(*id);
        }
        if !gone.is_empty() {
            self.join_pages();
        }
    }

    fn remove(&mut self, id: u64) {
        let Some(tile) = self.tiles.remove(&id) else {
            return;
        };
        self.moves += 1;
        let at = self.pages.iter().position(|p| p.id == tile.place.page);
        let Some(at) = at else { return };
        let page = &mut self.pages[at];
        page.allocator.deallocate(tile.alloc);
        if page.allocator.is_empty() {
            self.pages.remove(at);
        }
    }

    /// Empties the page with the least on it when the others have room for that to spare: its images
    /// get new places as they are asked for.
    fn join_pages(&mut self) {
        let shared = || self.pages.iter().filter(|page| page.shared);
        let Some(least) = shared().min_by_key(|page| page.used()) else {
            return;
        };
        let (id, used) = (least.id, least.used());
        let room: u64 = shared()
            .filter(|page| page.id != id)
            .map(|page| page.area() - page.used())
            .sum();
        if used * 4 > FRAME_BYTES || used * 4 > least.area() || used * 4 > room {
            return;
        }
        let there = self.tiles.iter().filter(|(_, t)| t.place.page == id);
        let there: Vec<u64> = there.map(|(image, _)| *image).collect();
        for image in there {
            self.remove(image);
        }
    }

    /// The place of an image, once its texture has it. Copying it is planned if this frame has
    /// time for that.
    fn want(&mut self, image: &Arc<VnImage>) -> Option<Place> {
        if image.is_released() {
            return None;
        }
        if !self.tiles.contains_key(&image.id) {
            let tile = self.new_tile(image)?;
            self.tiles.insert(image.id, tile);
        }
        let tile = self.tiles.get_mut(&image.id)?;
        let version = image.version.load(Ordering::Acquire);
        if tile.synced != version {
            let bytes = byte_len(image.size) as u64;
            if self.queue.is_empty() || self.queued + bytes <= FRAME_BYTES {
                self.queue.push((Arc::downgrade(image), tile.synced));
                self.queued += bytes;
                self.moves += u64::from(tile.synced == 0);
                tile.synced = version;
            } else {
                self.waiting = true;
            }
        }
        (tile.synced != 0).then_some(tile.place)
    }

    fn new_tile(&mut self, image: &Arc<VnImage>) -> Option<Tile> {
        let [width, height] = image.size.map(|side| side.next_multiple_of(ALIGN));
        let wanted = size2(width as i32, height as i32);
        let long = width.max(height);
        if long > self.max_side {
            log::error!(
                "an image of {} by {} pixels is not shown: this GPU has textures of up to {}",
                image.size[0],
                image.size[1],
                self.max_side
            );
            return None;
        }
        let shared = long <= SHARED_SIDE;
        let known = (self.pages.iter_mut())
            .filter(|page| shared && page.shared)
            .find_map(|page| Some((page.id, page.allocator.allocate(wanted)?)));
        let (page, alloc) = match known {
            Some(known) => known,
            None => {
                let count = self.pages.iter().filter(|page| page.shared).count();
                let side = PAGE_SIDES[count.min(PAGE_SIDES.len() - 1)].max(long);
                let side = side.next_power_of_two().min(self.max_side);
                let side = if shared { [side; 2] } else { [width, height] };
                let mut page = Page::new(side, shared);
                let alloc = page.allocator.allocate(wanted)?;
                self.pages.push(page);
                (self.pages.last()?.id, alloc)
            }
        };
        let min = alloc.rectangle.min;
        Some(Tile {
            image: Arc::downgrade(image),
            alloc: alloc.id,
            place: Place {
                page,
                origin: [min.x as u32, min.y as u32],
            },
            synced: 0,
        })
    }

    /// Hands `copy` what a renderer's textures lack. One that has none yet (0), or lost them, gets
    /// the images anew with the next frames, and this says that there are more to come.
    pub fn take_changes<E>(
        &mut self,
        synced: &mut u64,
        mut copy: impl FnMut(VnImageRows) -> Result<(), E>,
    ) -> Result<bool, E> {
        let queue = std::mem::take(&mut self.queue);
        self.queued = 0;
        let lost = *synced != self.epoch;
        self.epoch += 1;
        *synced = self.epoch;
        if lost {
            for tile in self.tiles.values_mut() {
                tile.synced = 0;
            }
            self.moves += 1;
        }
        for (image, had) in queue {
            let Some(image) = image.upgrade() else {
                continue;
            };
            let Some(tile) = self.tiles.get_mut(&image.id) else {
                continue;
            };
            let content = image.content.lock();
            if image.is_released() {
                continue;
            }
            // It may have changed again since the frame was prepared.
            let had = if lost { 0 } else { had };
            tile.synced = image.version.load(Ordering::Acquire);
            for rect in changed(&image, &content, had) {
                copy_levels(&image, &content, tile.place, rect, &mut copy)?;
            }
        }
        Ok(std::mem::take(&mut self.waiting) || lost)
    }
}

/// The parts of an image a texture that has version `had` lacks.
fn changed(image: &VnImage, content: &MutexGuard<Content>, had: u64) -> Vec<[u32; 4]> {
    let known = content.changes.first().is_some_and(|(v, _)| *v <= had + 1);
    if had == 0 || !known {
        return vec![[0, 0, image.size[0], image.size[1]]];
    }
    let new = content.changes.iter().filter(|(v, _)| *v > had);
    new.map(|(_, rect)| *rect).collect()
}

fn copy_levels<E>(
    image: &VnImage,
    content: &Content,
    place: Place,
    rect: [u32; 4],
    copy: &mut impl FnMut(VnImageRows) -> Result<(), E>,
) -> Result<(), E> {
    let [width, height] = image.size;
    // Whole texels of the smallest level: none of them has a source outside.
    let from = [rect[0], rect[1]].map(|v| v / ALIGN * ALIGN);
    let to = [
        (rect[0] + rect[2]).next_multiple_of(ALIGN).min(width),
        (rect[1] + rect[3]).next_multiple_of(ALIGN).min(height),
    ];
    let mut size = [to[0] - from[0], to[1] - from[1]];
    let at = (from[1] as usize * width as usize + from[0] as usize) * 4;
    let mut rows = Cow::Borrowed(&content.pixels[at..]);
    let mut pitch = width * 4;
    for level in 0..LEVELS {
        if level > 0 {
            let (smaller, half) = halved(&rows, pitch, size);
            (rows, size, pitch) = (Cow::Owned(smaller), half, half[0] * 4);
        }
        copy(VnImageRows {
            page: place.page,
            level,
            rect: [
                (place.origin[0] + from[0]) >> level,
                (place.origin[1] + from[1]) >> level,
                size[0],
                size[1],
            ],
            bytes: &rows,
            pitch,
        })?;
    }
    Ok(())
}

/// The averages of two by two pixels; at an odd end the last ones count twice.
fn halved(rows: &[u8], pitch: u32, [width, height]: [u32; 2]) -> (Vec<u8>, [u32; 2]) {
    let half = [width.div_ceil(2), height.div_ceil(2)];
    let row = |y: u32| &rows[(y * pitch) as usize..][..width as usize * 4];
    let mut out = Vec::with_capacity(byte_len(half));
    for y in 0..half[1] {
        let (a, b) = (row(y * 2), row((y * 2 + 1).min(height - 1)));
        let average = |a: &[u8], b: &[u8], next: usize| {
            let sum = |i: usize| {
                u16::from(a[i]) + u16::from(a[next + i]) + u16::from(b[i]) + u16::from(b[next + i])
            };
            std::array::from_fn::<u8, 4, _>(|i| ((sum(i) + 2) / 4) as u8)
        };
        for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
            out.extend_from_slice(&average(a, b, 4));
        }
        if width % 2 == 1 {
            let last = (width as usize - 1) * 4;
            out.extend_from_slice(&average(&a[last..], &b[last..], 0));
        }
    }
    (out, half)
}

impl VnDrawingState {
    /// Follows the pictures: which are where, and what has to be copied for them. Those in sight
    /// come first.
    pub(crate) fn refresh_pictures(&mut self, painted: &VnPaintedDrawing) {
        let mut pages = painted.images.lock();
        let seen = (Arc::as_ptr(&painted.images) as usize, vn_image_changes());
        let settled = !self.pictures_changed && !self.order_changed;
        if settled && self.pictures_seen == (seen, pages.moves) {
            return;
        }
        for in_sight in [true, false] {
            for index in 0..self.order.len() {
                let part = self.order[index];
                let meta = &self.meta[part as usize];
                if meta.pictures.is_empty()
                    || self.in_sight(part, &meta.bounds, painted) != in_sight
                {
                    continue;
                }
                let data = meta.span.start + meta.span.items;
                let mut pictures = std::mem::take(&mut self.meta[part as usize].pictures);
                for picture in &mut pictures {
                    let queued = pages.queue.len();
                    let place = pages.want(&picture.image);
                    if pages.queue.len() != queued {
                        self.version += 1;
                    }
                    if place == picture.shown {
                        continue;
                    }
                    let texture = picture.texture();
                    picture.shown = place;
                    self.order_changed |= picture.texture() != texture;
                    let at = data + picture.record + record::PICTURE_PLACE;
                    let mut words = self.items.data()[at as usize];
                    record::place_picture(&mut words, place.map(|place| place.origin), LEVELS);
                    self.items.set(at, words);
                    self.version += 1;
                }
                self.meta[part as usize].pictures = pictures;
            }
        }
        self.pictures_changed = pages.waiting;
        self.unfinished |= pages.waiting;
        self.pictures_seen = (seen, pages.moves);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(size: [u32; 2], color: [u8; 4]) -> Arc<VnImage> {
        VnImage::new(size, color.repeat((size[0] * size[1]) as usize))
    }

    type Copied = Vec<(u64, u32, [u32; 4], Vec<u8>)>;

    fn copied(pages: &mut VnImagePages, synced: &mut u64) -> (Copied, bool) {
        let mut all = Vec::new();
        let more = pages.take_changes(synced, |rows| {
            let [_, _, width, height] = rows.rect;
            let lines = (0..height).flat_map(|y| {
                rows.bytes[(y * rows.pitch) as usize..][..width as usize * 4].to_vec()
            });
            all.push((rows.page, rows.level, rows.rect, lines.collect()));
            Ok::<_, ()>(())
        });
        (all, more.unwrap())
    }

    #[test]
    fn five_hundred_images_take_a_few_pages_and_none_when_they_are_dropped() {
        let mut pages = VnImagePages::new(16384);
        let images: Vec<_> = (0..500).map(|_| flat([256, 256], [9; 4])).collect();
        let mut synced = 0;
        let mut frames = 0;
        while images.iter().any(|image| pages.want(image).is_none()) {
            copied(&mut pages, &mut synced);
            frames += 1;
            assert!(frames < 100);
        }
        assert!(pages.pages.len() <= 11, "{:?}", pages.pages.len());
        let whole = pages.bytes();
        let kept = images[..40].to_vec();
        drop(images);
        pages.purge();
        for _ in 0..100 {
            kept.iter().for_each(|image| drop(pages.want(image)));
            copied(&mut pages, &mut synced);
        }
        assert!(pages.bytes() * 4 < whole);
        drop(kept);
        pages.purge();
        assert_eq!((pages.bytes(), pages.tiles.len()), (0, 0));
    }

    #[test]
    fn a_change_copies_its_rectangle_and_a_lost_gpu_gets_everything() {
        let mut pages = VnImagePages::new(4096);
        let image = flat([200, 100], [255, 0, 0, 255]);
        let mut synced = 0;
        pages.want(&image);
        let (first, _) = copied(&mut pages, &mut synced);
        assert_eq!(first.len(), LEVELS as usize);
        assert_eq!(first[0].2[2..], [200, 100]);

        image.write([70, 40, 2, 2], &[0, 255, 0, 255].repeat(4));
        pages.want(&image);
        let (change, more) = copied(&mut pages, &mut synced);
        assert!(!more);
        let origin = first[0].2;
        assert_eq!(change[0].2, [origin[0] + 64, origin[1] + 32, 32, 32]);
        // Of the 1024 pixels under the smallest level's texel, four are green.
        assert_eq!(change[5].2[2..], [1, 1]);
        assert_eq!(change[5].3, [254, 1, 0, 255]);
        pages.want(&image);
        assert!(copied(&mut pages, &mut synced).0.is_empty());

        synced = 0;
        assert!(copied(&mut pages, &mut synced).1);
        pages.want(&image);
        let (again, more) = copied(&mut pages, &mut synced);
        assert_eq!((again[0].2[2..].to_vec(), more), (vec![200, 100], false));
        assert_eq!(again[0].3[(40 * 200 + 70) * 4..][..4], [0, 255, 0, 255]);
    }

    #[test]
    fn a_released_image_gives_its_place_to_others() {
        let mut pages = VnImagePages::new(4096);
        let image = flat([256, 256], [1, 2, 3, 255]);
        assert!(pages.want(&image).is_some());
        image.release();
        image.replace(vec![0; 256 * 256 * 4]);
        assert!(image.content.lock().pixels.is_empty());
        pages.purge();
        assert_eq!(pages.bytes(), 0);
        assert!(pages.want(&image).is_none());
        assert!(copied(&mut pages, &mut 0).0.is_empty());
    }

    #[test]
    fn odd_sizes_shrink_without_a_foreign_edge() {
        let image = flat([5, 3], [10, 20, 30, 255]);
        let mut pages = VnImagePages::new(4096);
        pages.want(&image);
        let (levels, _) = copied(&mut pages, &mut 0);
        let sizes: Vec<_> = levels.iter().map(|(_, _, r, _)| [r[2], r[3]]).collect();
        assert_eq!(sizes, [[5, 3], [3, 2], [2, 1], [1, 1], [1, 1], [1, 1]]);
        for (.., pixels) in levels {
            assert!(pixels.chunks(4).all(|p| p == [10, 20, 30, 255]));
        }
    }
}
