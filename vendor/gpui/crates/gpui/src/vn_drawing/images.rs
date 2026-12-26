use super::{VnDrawTexture, VnDrawingState, VnPaintedDrawing, record};
use crate::support::collections::{FxHashMap, FxHashSet};
use etagere::{AllocId, AllocatorOptions, BucketedAtlasAllocator, size2};
use parking_lot::Mutex;
use std::{
    borrow::Cow,
    collections::VecDeque,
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
/// The pixels copied to the GPU for one frame at most, besides those of smaller levels.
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
    /// A copy older than this version lacks more than `changes` say.
    known_from: u64,
}

impl Content {
    fn note(&mut self, version: u64, rect: [u32; 4]) {
        self.changes.retain(|(_, older)| !covers(rect, *older));
        if self.changes.len() == MAX_CHANGES {
            self.known_from = self.changes.remove(0).0;
        }
        self.changes.push((version, rect));
    }
}

fn covers(outer: [u32; 4], inner: [u32; 4]) -> bool {
    (0..2).all(|axis| {
        outer[axis] <= inner[axis] && outer[axis] + outer[axis + 2] >= inner[axis] + inner[axis + 2]
    })
}

fn area([_, _, width, height]: [u32; 4]) -> u64 {
    u64::from(width) * u64::from(height)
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
                known_from: 0,
            }),
        })
    }

    #[allow(missing_docs)]
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Replaces all pixels. Says whether it still has any.
    pub fn replace(&self, mut pixels: Vec<u8>) -> bool {
        debug_assert_eq!(pixels.len(), byte_len(self.size));
        premultiply(&mut pixels);
        self.change([0, 0, self.size[0], self.size[1]], |own| *own = pixels)
    }

    /// Replaces the pixels of `rect` (origin, then size), which lies within the image. Says whether
    /// it still has any.
    pub fn write(&self, rect: [u32; 4], pixels: &[u8]) -> bool {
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
        })
    }

    fn change(&self, rect: [u32; 4], write: impl FnOnce(&mut Vec<u8>)) -> bool {
        let mut content = self.content.lock();
        if self.is_released() {
            return false;
        }
        write(&mut content.pixels);
        let version = self.version.load(Ordering::Relaxed) + 1;
        content.note(version, rect);
        self.version.store(version, Ordering::Release);
        drop(content);
        note_change();
        true
    }

    /// The version it has, and what a copy with version `had` lacks of it, in whole texels of the
    /// smallest level.
    fn newer_than(&self, had: Option<u64>) -> (u64, Vec<[u32; 4]>) {
        let content = self.content.lock();
        let version = self.version.load(Ordering::Acquire);
        let [width, height] = self.size;
        let Some(had) = had.filter(|had| *had >= content.known_from) else {
            return (version, vec![[0, 0, width, height]]);
        };
        let new = content.changes.iter().filter(|(v, _)| *v > had);
        let rects = new.map(|(_, [x, y, w, h])| {
            let [left, top] = [x, y].map(|v| v / ALIGN * ALIGN);
            let right = (x + w).next_multiple_of(ALIGN).min(width);
            let bottom = (y + h).next_multiple_of(ALIGN).min(height);
            [left, top, right - left, bottom - top]
        });
        let rects: Vec<_> = rects.collect();
        let around = rects.iter().copied().reduce(|a, b| {
            let [x, y] = [a[0].min(b[0]), a[1].min(b[1])];
            let right = (a[0] + a[2]).max(b[0] + b[2]);
            let bottom = (a[1] + a[3]).max(b[1] + b[3]);
            [x, y, right - x, bottom - y]
        });
        match around {
            Some(around) if rects.iter().map(|r| area(*r)).sum::<u64>() >= area(around) => {
                (version, vec![around])
            }
            _ => (version, rects),
        }
    }

    /// Gives its memory back. It shows nothing from the next frame on.
    pub fn release(&self) {
        let mut content = self.content.lock();
        self.released.store(true, Ordering::Release);
        *content = Content {
            pixels: Vec::new(),
            changes: Vec::new(),
            known_from: 0,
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
    /// Its images are moving to others, and no new one comes.
    closing: bool,
    /// The GPU had no memory for it, so there is no texture.
    refused: bool,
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
            closing: false,
            refused: false,
            allocator: BucketedAtlasAllocator::with_options(size, &options),
        }
    }

    fn area(&self) -> u64 {
        u64::from(self.side[0]) * u64::from(self.side[1])
    }

    fn used(&self) -> u64 {
        self.allocator.allocated_space() as u64
    }

    fn room(&mut self, size: [u32; 2]) -> Option<Room> {
        let size = size2(size[0] as i32, size[1] as i32);
        let alloc = self.allocator.allocate(size)?;
        let min = alloc.rectangle.min;
        Some(Room {
            alloc: alloc.id,
            place: Place {
                page: self.id,
                origin: [min.x as u32, min.y as u32],
            },
        })
    }
}

#[derive(Clone, Copy)]
struct Room {
    alloc: AllocId,
    place: Place,
}

/// What is still to be copied to bring an image to `version`.
struct Job {
    version: u64,
    rects: Vec<[u32; 4]>,
    /// The rows of the last of them that are planned.
    rows: u32,
}

struct Tile {
    image: Weak<VnImage>,
    room: Room,
    /// The version of the image `room` holds, or will once the plan is copied.
    ready: Option<u64>,
    /// Where it goes, once all of it is copied there.
    moving: Option<Room>,
    job: Option<Job>,
    /// In which of the queues it waits.
    queued: [bool; 2],
    /// The GPU had no memory for its page. It is not shown until another renderer asks.
    refused: bool,
}

impl Tile {
    fn has_work(&self, version: u64) -> bool {
        !self.refused && (self.moving.is_some() || self.ready != Some(version))
    }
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

/// A rectangle of an image to be copied for the frame that is being prepared.
struct Planned {
    image: u64,
    place: Place,
    rect: [u32; 4],
}

/// Which textures hold the images of one window's drawings, and what has to be copied into them.
///
/// A frame copies [`FRAME_BYTES`] at most, so a large image comes in bands. It is shown once all of
/// it is there, and one that moves is shown where it was until then.
#[derive(Default)]
pub struct VnImagePages {
    pages: Vec<Page>,
    tiles: FxHashMap<u64, Tile>,
    max_side: u32,
    /// The images with something to copy, those in sight first. One that is served goes to the
    /// back, so that an image that always changes keeps none waiting.
    queues: [VecDeque<u64>; 2],
    plan: Vec<Planned>,
    planned: u64,
    /// The rooms images left. A drawing prepared before may still name them in this frame.
    retired: Vec<Room>,
    /// Another number whenever an image lies elsewhere or came to its place.
    moves: u64,
    changes: u64,
    /// Which of the renderers that ask has the textures.
    epoch: u64,
    said_refused: bool,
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
        let pages = self.pages.iter().filter(|page| !page.refused);
        pages.map(|page| VnImagePage {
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

    /// Takes the room of images that were dropped or released. Only before the drawings of a frame
    /// are prepared: they must not name a page that is gone.
    pub(crate) fn purge(&mut self) {
        for room in std::mem::take(&mut self.retired) {
            self.free(room);
        }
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
        self.plan.retain(|planned| planned.image != id);
        self.free(tile.room);
        if let Some(room) = tile.moving {
            self.free(room);
        }
    }

    fn free(&mut self, room: Room) {
        let at = self.pages.iter().position(|p| p.id == room.place.page);
        let Some(at) = at else { return };
        let page = &mut self.pages[at];
        page.allocator.deallocate(room.alloc);
        if page.allocator.is_empty() {
            self.pages.remove(at);
        }
    }

    /// Has the images of the page with the least on it move, when the others have room for that to
    /// spare.
    fn join_pages(&mut self) {
        let shared = || self.pages.iter().filter(|page| page.shared);
        let Some(least) = shared().min_by_key(|page| page.used()) else {
            return;
        };
        let (from, used) = (least.id, least.used());
        let room: u64 = shared()
            .filter(|page| page.id != from)
            .map(|page| page.area() - page.used())
            .sum();
        let closing = shared().any(|page| page.closing);
        if closing || used * 4 > FRAME_BYTES || used * 4 > least.area() || used * 4 > room {
            return;
        }
        let there = self.tiles.iter().filter(|(_, t)| t.room.place.page == from);
        let there: Vec<(u64, [u32; 2])> = there
            .filter_map(|(id, tile)| Some((*id, tile.image.upgrade()?.size)))
            .collect();
        let mut rooms = Vec::new();
        for (id, size) in &there {
            let size = size.map(|side| side.next_multiple_of(ALIGN));
            let others = self.pages.iter_mut();
            let room = (others.filter(|page| page.shared && page.id != from))
                .find_map(|page| page.room(size));
            match room {
                Some(room) => rooms.push((*id, room)),
                None => {
                    rooms.into_iter().for_each(|(_, room)| self.free(room));
                    return;
                }
            }
        }
        for (id, room) in rooms {
            self.plan.retain(|planned| planned.image != id);
            if let Some(tile) = self.tiles.get_mut(&id) {
                tile.moving = Some(room);
                tile.job = None;
                if !std::mem::replace(&mut tile.queued[1], true) {
                    self.queues[1].push_back(id);
                }
            }
        }
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == from) {
            page.closing = true;
        }
        self.moves += 1;
    }

    /// Asks for the newest version of an image to be copied.
    fn request(&mut self, image: &Arc<VnImage>, in_sight: bool) {
        if image.is_released() {
            return;
        }
        if !self.tiles.contains_key(&image.id) {
            let Some(tile) = self.new_tile(image) else {
                return;
            };
            self.tiles.insert(image.id, tile);
        }
        let Some(tile) = self.tiles.get_mut(&image.id) else {
            return;
        };
        let queue = usize::from(!in_sight);
        let waits = tile.queued[0] || tile.queued[queue];
        if !waits && tile.has_work(image.version.load(Ordering::Acquire)) {
            tile.queued[queue] = true;
            self.queues[queue].push_back(image.id);
        }
    }

    /// Plans what is copied for the coming frame, as far as its budget goes.
    fn plan(&mut self) {
        for queue in 0..self.queues.len() {
            while let Some(id) = self.queues[queue].front().copied() {
                if !self.serve(id) {
                    return;
                }
                self.queues[queue].pop_front();
                if let Some(tile) = self.tiles.get_mut(&id) {
                    // What changed since its copy began may lie in rows copied before.
                    let image = tile.image.upgrade().filter(|image| !image.is_released());
                    let version = image.map(|image| image.version.load(Ordering::Acquire));
                    tile.queued[queue] = version.is_some_and(|version| tile.has_work(version));
                    if tile.queued[queue] {
                        self.queues[queue].push_back(id);
                    }
                }
            }
        }
    }

    /// Plans the copies of one image. Says whether the budget was enough for all of them.
    fn serve(&mut self, id: u64) -> bool {
        let Some(tile) = self.tiles.get_mut(&id) else {
            return true;
        };
        let Some(image) = tile.image.upgrade().filter(|image| !image.is_released()) else {
            return true;
        };
        if !tile.has_work(image.version.load(Ordering::Acquire)) {
            return true;
        }
        let had = tile.ready.filter(|_| tile.moving.is_none());
        let job = tile.job.get_or_insert_with(|| {
            let (version, rects) = image.newer_than(had);
            Job {
                version,
                rects,
                rows: 0,
            }
        });
        let place = tile.moving.unwrap_or(tile.room).place;
        while let Some([x, y, width, height]) = job.rects.last().copied() {
            let row = u64::from(width) * 4;
            let room = (FRAME_BYTES.saturating_sub(self.planned) / row).min(u64::from(u32::MAX));
            let left = height - job.rows;
            // A band ends at a whole texel of every level.
            let rows = match u64::from(left) <= room {
                true => left,
                false => room as u32 / ALIGN * ALIGN,
            };
            if rows == 0 {
                return false;
            }
            self.plan.push(Planned {
                image: id,
                place,
                rect: [x, y + job.rows, width, rows],
            });
            self.planned += row * u64::from(rows);
            job.rows += rows;
            if job.rows == height {
                job.rects.pop();
                job.rows = 0;
            }
        }
        if tile.ready.is_none() || tile.moving.is_some() {
            self.moves += 1;
        }
        tile.ready = Some(job.version);
        tile.job = None;
        if let Some(room) = tile.moving.take() {
            self.retired.push(std::mem::replace(&mut tile.room, room));
        }
        true
    }

    /// Where an image is, once all of it is there.
    fn place(&self, image: &VnImage) -> Option<Place> {
        let tile = self.tiles.get(&image.id)?;
        let shown = tile.ready.is_some() && !tile.refused && !image.is_released();
        shown.then_some(tile.room.place)
    }

    /// Whether the next frame has something to do here.
    fn is_waiting(&self) -> bool {
        self.queues.iter().any(|queue| !queue.is_empty()) || !self.retired.is_empty()
    }

    fn new_tile(&mut self, image: &Arc<VnImage>) -> Option<Tile> {
        let size = image.size.map(|side| side.next_multiple_of(ALIGN));
        let long = size[0].max(size[1]);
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
            .filter(|page| shared && page.shared && !page.closing)
            .find_map(|page| page.room(size));
        let room = match known {
            Some(room) => room,
            None => {
                let count = self.pages.iter().filter(|page| page.shared).count();
                let side = PAGE_SIDES[count.min(PAGE_SIDES.len() - 1)].max(long);
                let side = side.next_power_of_two().min(self.max_side);
                let side = if shared { [side; 2] } else { size };
                let mut page = Page::new(side, shared);
                let room = page.room(size)?;
                self.pages.push(page);
                room
            }
        };
        Some(Tile {
            image: Arc::downgrade(image),
            room,
            ready: None,
            moving: None,
            job: None,
            queued: [false; 2],
            refused: false,
        })
    }

    /// Gives a page up that the GPU has no memory for. The drawings have to follow the pictures
    /// again before they are drawn: they may name it.
    pub fn refuse(&mut self, id: u64, error: &dyn std::fmt::Display) {
        let Some(page) = self.pages.iter_mut().find(|page| page.id == id) else {
            return;
        };
        page.refused = true;
        page.shared = false;
        if !std::mem::replace(&mut self.said_refused, true) {
            let [width, height] = page.side;
            log::error!(
                "images are not shown, the GPU has no room for {width} by {height} pixels: {error}"
            );
        }
        for tile in self.tiles.values_mut() {
            if tile.room.place.page == id || tile.moving.is_some_and(|to| to.place.page == id) {
                tile.refused = true;
                tile.job = None;
            }
        }
        let tiles = &self.tiles;
        let refused = |id: &u64| tiles.get(id).is_some_and(|tile| tile.refused);
        self.plan.retain(|planned| !refused(&planned.image));
        self.planned = self.plan.iter().map(|planned| area(planned.rect) * 4).sum();
        self.moves += 1;
    }

    /// Forgets what was copied unless `synced` says that this renderer has it. One without its
    /// textures passes 0.
    fn meet(&mut self, synced: &mut u64) {
        if *synced == self.epoch && *synced != 0 {
            return;
        }
        self.epoch += 1;
        *synced = self.epoch;
        self.moves += 1;
        self.plan.clear();
        self.planned = 0;
        for tile in self.tiles.values_mut() {
            tile.ready = None;
            tile.job = None;
            tile.refused = false;
        }
        for page in &mut self.pages {
            page.refused = false;
        }
    }

    /// Hands `copy` what was planned for this frame, once the pages have their textures. After an
    /// error it gives the page up ([`Self::refuse`]) and returns false.
    pub fn take_changes<E: std::fmt::Display>(
        &mut self,
        mut copy: impl FnMut(VnImageRows) -> Result<(), E>,
    ) -> bool {
        self.planned = 0;
        let mut all = true;
        for Planned { image, place, rect } in std::mem::take(&mut self.plan) {
            let tile = self.tiles.get(&image).filter(|tile| !tile.refused);
            let Some(image) = tile.and_then(|tile| tile.image.upgrade()) else {
                continue;
            };
            let content = image.content.lock();
            if image.is_released() {
                continue;
            }
            if let Err(error) = copy_levels(&image, &content, place, rect, &mut copy) {
                self.refuse(place.page, &error);
                all = false;
            }
        }
        all
    }
}

fn copy_levels<E>(
    image: &VnImage,
    content: &Content,
    place: Place,
    [x, y, width, height]: [u32; 4],
    copy: &mut impl FnMut(VnImageRows) -> Result<(), E>,
) -> Result<(), E> {
    let at = (y as usize * image.size[0] as usize + x as usize) * 4;
    let mut rows = Cow::Borrowed(&content.pixels[at..]);
    let mut size = [width, height];
    let mut pitch = image.size[0] * 4;
    for level in 0..LEVELS {
        if level > 0 {
            let (smaller, half) = halved(&rows, pitch, size);
            (rows, size, pitch) = (Cow::Owned(smaller), half, half[0] * 4);
        }
        copy(VnImageRows {
            page: place.page,
            level,
            rect: [
                (place.origin[0] + x) >> level,
                (place.origin[1] + y) >> level,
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
    /// Readies the pictures for a renderer that is about to copy the drawing. `synced` is its own
    /// for the textures of this window's images, 0 while it has none.
    pub fn follow_pictures(&mut self, painted: &VnPaintedDrawing, synced: &mut u64) {
        painted.images.lock().meet(synced);
        if self.picture_count > 0 {
            self.refresh_pictures(painted);
            self.refresh_order();
        }
    }

    /// Follows the pictures: which are where, and what has to be copied for them. Those in sight
    /// come first.
    pub(crate) fn refresh_pictures(&mut self, painted: &VnPaintedDrawing) {
        let mut pages = painted.images.lock();
        let seen = (Arc::as_ptr(&painted.images) as usize, vn_image_changes());
        let settled = !self.pictures_changed && !self.order_changed;
        if settled && self.pictures_seen == (seen, pages.moves) {
            return;
        }
        for part in &self.order {
            let meta = &self.meta[*part as usize];
            if !meta.pictures.is_empty() {
                let in_sight = self.in_sight(*part, &meta.bounds, painted);
                for picture in &meta.pictures {
                    pages.request(&picture.image, in_sight);
                }
            }
        }
        pages.plan();
        let planned: FxHashSet<u64> = pages.plan.iter().map(|planned| planned.image).collect();
        for index in 0..self.order.len() {
            let part = self.order[index] as usize;
            if self.meta[part].pictures.is_empty() {
                continue;
            }
            let data = self.meta[part].span.start + self.meta[part].span.items;
            let mut pictures = std::mem::take(&mut self.meta[part].pictures);
            for picture in &mut pictures {
                self.version += u64::from(planned.contains(&picture.image.id));
                let place = pages.place(&picture.image);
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
            self.meta[part].pictures = pictures;
        }
        self.pictures_changed = pages.is_waiting();
        self.unfinished |= self.pictures_changed;
        self.pictures_seen = (seen, pages.moves);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(size: [u32; 2], color: [u8; 4]) -> Arc<VnImage> {
        VnImage::new(size, color.repeat((size[0] * size[1]) as usize))
    }

    /// A renderer with the largest level of its textures.
    #[derive(Default)]
    struct Gpu {
        textures: FxHashMap<u64, (u32, Vec<u8>)>,
        synced: u64,
        copied: Vec<(u32, [u32; 4])>,
        /// The widest texture there is memory for, if not any.
        widest: Option<u32>,
    }

    impl Gpu {
        /// Shows `images` once, with the steps a window and a renderer take.
        fn frame(&mut self, pages: &mut VnImagePages, images: &[Arc<VnImage>]) {
            let ask = |pages: &mut VnImagePages| {
                images.iter().for_each(|image| pages.request(image, true));
                pages.plan();
            };
            pages.purge();
            ask(pages);
            loop {
                pages.meet(&mut self.synced);
                ask(pages);
                if self.copy(pages) {
                    break;
                }
            }
        }

        fn copy(&mut self, pages: &mut VnImagePages) -> bool {
            let made: Vec<_> = pages.pages().collect();
            if let Some(page) =
                (made.iter()).find(|page| self.widest.is_some_and(|w| page.width > w))
            {
                pages.refuse(page.id, &"no memory");
                return false;
            }
            let known = std::mem::take(&mut self.textures);
            for page in pages.pages() {
                let texels = (page.width * page.height) as usize;
                let made = || (page.width, vec![0xee; texels * 4]);
                let texture = known.get(&page.id).cloned().unwrap_or_else(made);
                self.textures.insert(page.id, texture);
            }
            self.copied.clear();
            let done = pages.take_changes(|rows| {
                self.copied.push((rows.level, rows.rect));
                if rows.level > 0 {
                    return Ok::<_, &str>(());
                }
                let (side, texels) = self.textures.get_mut(&rows.page).unwrap();
                let [x, y, width, height] = rows.rect;
                for line in 0..height {
                    let from = &rows.bytes[(line * rows.pitch) as usize..][..width as usize * 4];
                    let at = ((y + line) * *side + x) as usize * 4;
                    texels[at..at + from.len()].copy_from_slice(from);
                }
                Ok(())
            });
            assert!(done);
            let bytes = |rect: &[u32; 4]| area(*rect) * 4;
            let largest = self.copied.iter().filter(|(level, _)| *level == 0);
            assert!(largest.map(|(_, rect)| bytes(rect)).sum::<u64>() <= FRAME_BYTES);
            done
        }

        /// What is seen of an image, all of it, if it is shown.
        fn seen(&self, pages: &VnImagePages, image: &VnImage) -> Option<Vec<u8>> {
            let Place { page, origin } = pages.place(image)?;
            let (side, texels) = &self.textures[&page];
            let row = |y: u32| {
                let at = ((origin[1] + y) * side + origin[0]) as usize * 4;
                &texels[at..at + image.size[0] as usize * 4]
            };
            Some((0..image.size[1]).flat_map(row).copied().collect())
        }

        fn shows(&self, pages: &VnImagePages, image: &VnImage) -> bool {
            let seen = self.seen(pages, image);
            // Shown is shown whole: no texel of a texture nothing was copied to.
            seen.is_some_and(|seen| {
                assert!(seen == image.content.lock().pixels);
                true
            })
        }
    }

    #[test]
    fn five_hundred_images_take_a_few_pages_and_none_when_they_are_dropped() {
        let mut pages = VnImagePages::new(16384);
        let mut images: Vec<_> = (0..500)
            .map(|i| flat([256, 256], [i as u8, 9, 9, 255]))
            .collect();
        let mut gpu = Gpu::default();
        for frame in 0.. {
            gpu.frame(&mut pages, &images);
            if images.iter().all(|image| pages.place(image).is_some()) {
                break;
            }
            assert!(frame < 100);
        }
        assert!(images.iter().all(|image| gpu.shows(&pages, image)));
        assert!(pages.pages.len() <= 11, "{:?}", pages.pages.len());
        let whole = pages.bytes();
        // What is left moves together, seen all the while.
        while images.len() > 8 {
            images.truncate(images.len() * 2 / 3);
            for _ in 0..4 {
                gpu.frame(&mut pages, &images);
                assert!(images.iter().all(|image| gpu.shows(&pages, image)));
            }
        }
        assert!(!pages.is_waiting());
        assert!(pages.bytes() * 4 < whole);
        drop(images);
        pages.purge();
        assert_eq!((pages.bytes(), pages.tiles.len()), (0, 0));
    }

    #[test]
    fn a_change_copies_its_rectangle_and_a_lost_gpu_gets_everything() {
        let mut pages = VnImagePages::new(4096);
        let images = [flat([200, 100], [255, 0, 0, 255])];
        let mut gpu = Gpu::default();
        gpu.frame(&mut pages, &images);
        assert_eq!(gpu.copied.len(), LEVELS as usize);
        let [x, y, ..] = gpu.copied[0].1;
        images[0].write([70, 40, 2, 2], &[0, 255, 0, 255].repeat(4));
        gpu.frame(&mut pages, &images);
        assert_eq!(gpu.copied[0].1, [x + 64, y + 32, 32, 32]);
        assert_eq!(gpu.copied[5].1[2..], [1, 1]);
        assert!(gpu.shows(&pages, &images[0]));
        gpu.frame(&mut pages, &images);
        assert!(gpu.copied.is_empty());

        gpu = Gpu::default();
        gpu.frame(&mut pages, &images);
        assert!(gpu.shows(&pages, &images[0]));
    }

    #[test]
    fn a_renderer_that_lost_its_textures_shows_only_what_it_has_again() {
        let mut pages = VnImagePages::new(4096);
        let images: Vec<_> = (1..4).map(|i| flat([1024, 1024], [i, i, i, 255])).collect();
        let mut gpu = Gpu::default();
        (0..3).for_each(|_| gpu.frame(&mut pages, &images));
        assert!(images.iter().all(|image| gpu.shows(&pages, image)));
        gpu = Gpu::default();
        for shown in 1..=3 {
            gpu.frame(&mut pages, &images);
            let seen = images.iter().filter(|image| gpu.shows(&pages, image));
            assert_eq!(seen.count(), shown);
        }
    }

    #[test]
    fn the_largest_image_comes_in_bands() {
        let mut pages = VnImagePages::new(16384);
        let side = VN_IMAGE_SIDE;
        let image = VnImage::new([side, side], vec![0; byte_len([side, side])]);
        let (mut synced, mut frames, mut rows) = (0, 0, 0);
        pages.meet(&mut synced);
        while pages.place(&image).is_none() {
            pages.request(&image, true);
            pages.plan();
            let mut bytes = 0;
            let done = pages.take_changes(|copy| {
                bytes += area(copy.rect) * 4;
                rows += copy.rect[3] * u32::from(copy.level == 0);
                Ok::<_, &str>(())
            });
            assert!(done);
            assert!(bytes <= FRAME_BYTES * 4 / 3 && frames < 100);
            frames += 1;
        }
        assert_eq!((rows, pages.is_waiting()), (side, false));
    }

    #[test]
    fn a_change_behind_the_band_being_copied_is_not_lost() {
        use crate::{Bounds, ScaledPixels, point, px, size};
        let side = 2048;
        let image = flat([side; 2], [1, 1, 1, 255]);
        let drawing = Arc::new(crate::VnDrawing::default());
        let mut state = drawing.lock();
        let world = state.add_world().unwrap();
        let part = state.add_part(world);
        let mut paint = crate::VnPartPaint::default();
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(9.), px(9.)));
        let source = [0., 0., side as f32, side as f32];
        paint.picture(&image, source, bounds, false, 1.);
        assert!(state.store_part(part, &mut paint).is_ok());
        state.set_order(&[part]);
        drop(state);
        let window = Bounds::new(Default::default(), size(ScaledPixels(9.), ScaledPixels(9.)));
        let painted = VnPaintedDrawing {
            order: 0,
            bounds: window,
            content_mask: crate::ContentMask::rect(window),
            transformation: crate::TransformationMatrix::unit(),
            origin: Default::default(),
            scale: 1.,
            opacity: 1.,
            drawing,
            glyphs: Default::default(),
            images: Arc::new(Mutex::new(VnImagePages::new(4096))),
        };
        let mut gpu = Gpu::default();
        for frame in 0.. {
            if frame == 2 {
                assert!(painted.images.lock().place(&image).is_none());
                image.write([0, 0, 4, 4], &[9; 64]);
            }
            let mut state = painted.drawing.lock();
            state.give_up();
            state.refresh_pictures(&painted);
            state.follow_pictures(&painted, &mut gpu.synced);
            gpu.copy(&mut painted.images.lock());
            if !state.is_unfinished() {
                break;
            }
            assert!(frame < 20);
        }
        assert!(gpu.shows(&painted.images.lock(), &image));
    }

    #[test]
    fn changes_between_two_frames_are_copied_once() {
        let mut pages = VnImagePages::new(4096);
        let images = [flat([512, 512], [1; 4])];
        let mut gpu = Gpu::default();
        gpu.frame(&mut pages, &images);
        for i in 0..40u8 {
            images[0].replace(vec![i; byte_len([512, 512])]);
        }
        gpu.frame(&mut pages, &images);
        assert_eq!(gpu.copied.len(), LEVELS as usize);
        for i in 0..40 {
            images[0].write([i, i, 64, 64], &[i as u8; 64 * 64 * 4]);
        }
        gpu.frame(&mut pages, &images);
        let largest = gpu.copied.iter().filter(|(level, _)| *level == 0);
        assert!(largest.map(|(_, rect)| area(*rect)).sum::<u64>() <= 512 * 512);
        assert!(gpu.shows(&pages, &images[0]) && !pages.is_waiting());
    }

    #[test]
    fn an_image_that_always_changes_keeps_no_other_waiting() {
        let mut pages = VnImagePages::new(4096);
        let mut images = vec![flat([1024, 1024], [0; 4])];
        images.extend((1..6).map(|i| flat([256, 256], [i, i, i, 255])));
        let mut gpu = Gpu::default();
        for i in 0..4 {
            images[0].replace(vec![i; byte_len([1024, 1024])]);
            gpu.frame(&mut pages, &images);
        }
        assert!(images[1..].iter().all(|image| gpu.shows(&pages, image)));
        assert!(pages.place(&images[0]).is_some());
    }

    #[test]
    fn an_image_without_memory_on_the_gpu_is_left_out_and_asks_for_no_frame() {
        let mut pages = VnImagePages::new(4096);
        let images = [flat([2048, 1200], [1; 4]), flat([100, 100], [2; 4])];
        let mut gpu = Gpu {
            widest: Some(1024),
            ..Default::default()
        };
        for _ in 0..2 {
            gpu.frame(&mut pages, &images);
            assert!(pages.place(&images[0]).is_none());
            assert!(gpu.shows(&pages, &images[1]) && !pages.is_waiting());
        }
        // Another renderer may have the memory.
        gpu = Gpu::default();
        (0..4).for_each(|_| gpu.frame(&mut pages, &images));
        assert!(images.iter().all(|image| gpu.shows(&pages, image)));
    }

    #[test]
    fn a_released_image_gives_its_place_to_others() {
        let mut pages = VnImagePages::new(4096);
        let images = [flat([256, 256], [1, 2, 3, 255])];
        let mut gpu = Gpu::default();
        gpu.frame(&mut pages, &images);
        images[0].release();
        assert!(!images[0].replace(vec![0; 256 * 256 * 4]));
        assert!(images[0].content.lock().pixels.is_empty());
        assert!(pages.place(&images[0]).is_none());
        gpu.frame(&mut pages, &images);
        assert_eq!((pages.bytes(), gpu.copied.len()), (0, 0));
    }

    #[test]
    fn odd_sizes_shrink_without_a_foreign_edge() {
        let image = flat([5, 3], [10, 20, 30, 255]);
        let mut pages = VnImagePages::new(4096);
        pages.meet(&mut 0);
        pages.request(&image, true);
        pages.plan();
        let mut sizes = Vec::new();
        let done = pages.take_changes(|rows| {
            let [_, _, width, height] = rows.rect;
            sizes.push([width, height]);
            for y in 0..height {
                let line = &rows.bytes[(y * rows.pitch) as usize..][..width as usize * 4];
                assert!(line.chunks(4).all(|p| p == [10, 20, 30, 255]));
            }
            Ok::<_, &str>(())
        });
        assert!(done);
        assert_eq!(sizes, [[5, 3], [3, 2], [2, 1], [1, 1], [1, 1], [1, 1]]);
    }
}
