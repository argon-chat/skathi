use super::*;
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(super) struct PixelLayout {
    pub(super) width: u32,
    pub(super) height: u32,
    stride: usize,
    bgra: bool,
}

impl PixelLayout {
    pub(super) fn tight(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            stride: width as usize * 4,
            bgra: false,
        }
    }

    pub(super) fn size(self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    pub(super) fn packed(self) -> bool {
        self.stride == self.width as usize * 4 && !self.bgra
    }

    fn required(self) -> Option<usize> {
        self.stride
            .checked_mul(self.height as usize - 1)?
            .checked_add(self.width as usize * 4)
    }

    pub(super) fn scratch(
        self,
        scope: Option<&Arc<crate::permissions::Scope>>,
    ) -> Result<Option<Charge>, Failure> {
        scope
            .filter(|_| !self.packed())
            .map(|s| Charge::new(s, self.size()))
            .transpose()
    }

    pub(super) fn rgba(self, bytes: &[u8]) -> Cow<'_, [u8]> {
        if self.packed() {
            return Cow::Borrowed(&bytes[..self.size()]);
        }
        let mut out = Vec::with_capacity(self.size());
        for row in bytes.chunks(self.stride).take(self.height as usize) {
            out.extend_from_slice(&row[..self.width as usize * 4]);
        }
        if self.bgra {
            swap_channels(&mut out);
        }
        Cow::Owned(out)
    }
}

fn swap_channels(bytes: &mut [u8]) {
    for p in bytes.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

pub(super) unsafe fn dimensions(g: *mut c_void, w: u64, h: u64) -> Js<(u32, u32)> {
    // SAFETY: arguments belong to the calling context.
    unsafe {
        let w = count(g, w, "Image width")?;
        let h = count(g, h, "Image height")?;
        let side = if scoped::scope(g).is_some() {
            scoped::SIDE
        } else {
            MAX_SIDE
        } as usize;
        if w == 0 || h == 0 || w > side || h > side || w * h > MAX_PIXELS as usize {
            return range_error(
                g,
                &format!("Use image dimensions from 1 to {side} and at most {MAX_PIXELS} pixels"),
            );
        }
        Ok((w as u32, h as u32))
    }
}

unsafe fn reserve(g: *mut c_void, len: usize) -> Js<Option<Charge>> {
    // SAFETY: the owner of the active VM is registered with the task pump.
    unsafe {
        admitted(
            g,
            scoped::scope(g).map(|s| Charge::new(&s, len)).transpose(),
        )
    }
}

std_fn!(pub(super) fn image_new(g, args) {
    let (width, height) = dimensions(g, args.arg(0).0, args.arg(1).0)?;
    let len = PixelLayout::tight(width, height).size();
    let charge = reserve(g, len)?;
    make_image(
        g,
        (
            Pixels {
                width,
                height,
                rgba: vec![0; len],
            },
            charge,
        ),
    )
});

std_fn!(pub(super) fn image_copy(g, args) {
    let (width, height) = dimensions(g, args.arg(0).0, args.arg(1).0)?;
    let len = PixelLayout::tight(width, height).size();
    let charge = reserve(g, len)?;
    let source = args.arg(2).0;
    if hold_bytes(g, source).is_some_and(|view| view.shared) {
        return type_error(g, "Image.fromPixels expects unshared bytes");
    }
    let bytes = bytes_arg(g, source, "Image.fromPixels")?;
    let Some(data) = bytes.get(..len) else {
        return range_error(g, "Image.fromPixels needs four bytes per pixel");
    };
    let rgba = data.to_vec();
    drop(bytes);
    make_image(
        g,
        (
            Pixels {
                width,
                height,
                rgba,
            },
            charge,
        ),
    )
});

std_fn!(pub(super) fn image_wrap(g, args) {
    let source = args.arg(0).0;
    let opts = args.arg(1).0;
    let (width, height) = dimensions(
        g,
        try_option(g, opts, "width")?,
        try_option(g, opts, "height")?,
    )?;
    let mut layout = PixelLayout::tight(width, height);
    let stride = try_option(g, opts, "bytesPerRow")?;
    if stride != UNDEF {
        let n = count(g, stride, "Image.wrap: bytesPerRow")?;
        if n < layout.stride {
            return range_error(g, "Image.wrap: bytesPerRow must hold four bytes per pixel");
        }
        layout.stride = n;
    }
    if let v = try_option(g, opts, "format")?
        && v != UNDEF
    {
        layout.bgra = match string(g, v, "Image.wrap: format")?.as_str() {
            "rgba8" => false,
            "bgra8" => true,
            _ => return type_error(g, "Image.wrap: use rgba8 or bgra8"),
        };
    }
    let Some(needed) = layout.required() else {
        return range_error(
            g,
            "Image.wrap: the specified rows exceed the addressable size",
        );
    };
    let short = "Image.wrap: the buffer is too short for the specified rows";
    let (owner, offset, len) = if let Some(region) = memory::region_of(g, source, &"Image.wrap")? {
        (source, 0, region.len())
    } else {
        let mut buffer = source;
        if glue::rjs_view_buffer(g, source, &mut buffer) != 0 {
            buffer = source;
        }
        let Some(view) = hold_bytes(g, source) else {
            return type_error(g, "Image.wrap expects a NativeBuffer, ArrayBuffer or view");
        };
        let (offset, len) = (view.byte_offset, view.byte_length);
        drop(view);
        if detached(g, buffer) {
            return dom(g, "InvalidStateError", "Image.wrap: the buffer is detached");
        }
        if len < needed {
            return range_error(g, short);
        }
        let Some(owner) = memory::buffer_owner(g, buffer) else {
            let (region, fresh) = Region::take_buffer(g, buffer, offset, len, |size| reserve(g, size))?;
            return from_region(g, layout, region, fresh);
        };
        (owner, offset, len)
    };
    if len < needed {
        return range_error(g, short);
    }
    let (original, pixels) = memory::lend_to_image(g, owner, offset, len)?;
    let image = from_region(g, layout, pixels, false)?;
    image_state(g, image)?.original = Some(original);
    slot_set(g, image, LENDER, owner);
    Ok(image)
});

std_fn!(pub(super) fn image_stride(g, args) {
    let state = current(g, args.this().0)?;
    Ok(enc_f64(if state.region.is_some() {
        state.layout.stride as f64
    } else {
        0.0
    }))
});

std_fn!(pub(super) fn image_format(g, args) {
    Ok(js_string(
        g,
        if current(g, args.this().0)?.layout.bgra {
            "bgra8"
        } else {
            "rgba8"
        },
    ))
});

unsafe fn available(g: *mut c_void, this: u64) -> Js<(PixelLayout, Region)> {
    // SAFETY: no script runs between checking the live image and cloning its region.
    unsafe {
        let state = current(g, this)?;
        if state.busy != 0 {
            return dom(
                g,
                "InvalidStateError",
                "Wait for the crop, resize or encode to finish",
            );
        }
        let Some(region) = state.region.clone() else {
            return dom(g, "InvalidStateError", "The image is closed");
        };
        Ok((state.layout, region))
    }
}

pub(super) unsafe fn take_pixels(g: *mut c_void, this: u64) -> Js<(PixelLayout, Region)> {
    // SAFETY: detach every JS view before releasing the image's reference.
    unsafe {
        let pixels = available(g, this)?;
        if glue::rjs_arraybuffer_detach(g, slot_get(g, this, BUFFER)) != 0 {
            return dom(g, "InvalidStateError", "The pixels are pinned");
        }
        image_state(g, this)?.region = None;
        Ok(pixels)
    }
}

std_fn!(pub(super) fn image_to_native(g, args) {
    let this = args.this().0;
    let (_, region) = take_pixels(g, this)?;
    if let Some(owner) = release_lender(g, this, Some(&region)) {
        return Ok(owner);
    }
    memory::make(g, region).ok_or_else(|| {
        host::throw(g, "RangeError", "The image is too large for a NativeBuffer");
        Thrown
    })
});

unsafe fn integer(g: *mut c_void, v: u64) -> Js<i64> {
    // SAFETY: arguments belong to the calling context.
    unsafe {
        let n = number(g, v)?;
        if n.fract() != 0.0 || n.abs() > 9_007_199_254_740_991.0 {
            return range_error(g, "Use safe integers for the rectangle");
        }
        Ok(n as i64)
    }
}

fn clip(s: i64, d: i64, n: i64, src: u32, dst: u32) -> Option<(usize, usize, usize)> {
    let start = 0.max(-s).max(-d);
    let end = n.min(src as i64 - s).min(dst as i64 - d);
    (end > start).then(|| {
        (
            (s + start) as usize,
            (d + start) as usize,
            (end - start) as usize,
        )
    })
}

std_fn!(pub(super) fn image_blit(g, args) {
    let opts = args.arg(1).0;
    let field = |key| integer(g, try_option(g, opts, key)?);
    let (sx, sy, sw, sh, dx, dy) = (
        field("sx")?,
        field("sy")?,
        field("sw")?,
        field("sh")?,
        field("dx")?,
        field("dy")?,
    );
    if sw <= 0 || sh <= 0 {
        return range_error(g, "Image.blit needs a positive width and height");
    }
    let (src, source) = available(g, args.arg(0).0)?;
    let (dst, target) = available(g, args.this().0)?;
    let Some((sx, dx, w)) = clip(sx, dx, sw, src.width, dst.width) else {
        return Ok(UNDEF);
    };
    let Some((sy, dy, h)) = clip(sy, dy, sh, src.height, dst.height) else {
        return Ok(UNDEF);
    };
    let reverse = source.same(&target) && dy > sy;
    for i in 0..h {
        let y = if reverse { h - 1 - i } else { i };
        // SAFETY: the clipped rows are within both live regions. No script runs during the
        // copy, and bottom-up traversal plus memmove covers overlapping self-blits.
        let from = source.ptr().add((sy + y) * src.stride + sx * 4);
        let to = target.ptr().add((dy + y) * dst.stride + dx * 4);
        std::ptr::copy(from, to, w * 4);
        if src.bgra != dst.bgra {
            swap_channels(std::slice::from_raw_parts_mut(to, w * 4));
        }
    }
    Ok(UNDEF)
});

fn intersection(origin: i64, length: i64, limit: u32) -> Option<(usize, usize)> {
    let start = origin.max(0);
    let end = (origin + length).min(limit as i64);
    (end > start).then(|| (start as usize, (end - start) as usize))
}

std_fn!(pub(super) fn image_crop(g, args) {
    Ok(promise_of(g, || {
        let (x, y, w, h) = (
            integer(g, args.arg(0).0)?,
            integer(g, args.arg(1).0)?,
            integer(g, args.arg(2).0)?,
            integer(g, args.arg(3).0)?,
        );
        if w <= 0 || h <= 0 {
            return range_error(g, "Image.crop needs a positive width and height");
        }
        let this = args.this().0;
        if current(g, this)?.busy != 0 {
            return dom(g, "InvalidStateError", "Image.crop: wait for the other readers to finish");
        }
        transform(g, this, "Image.crop", move |scope, src, bytes| {
            let horizontal = intersection(x, w, src.width);
            let vertical = intersection(y, h, src.height);
            let (x, y, w, h) = match (horizontal, vertical) {
                (Some((x, w)), Some((y, h))) => (x, y, w, h),
                _ => (0, 0, 0, 0),
            };
            let len = w * h * 4;
            let charge = scope.map(|s| Charge::new(s, len)).transpose()?;
            let mut rgba = Vec::with_capacity(len);
            for row in y..y + h {
                let at = row * src.stride + x * 4;
                rgba.extend_from_slice(&bytes[at..at + w * 4]);
            }
            if src.bgra {
                swap_channels(&mut rgba);
            }
            Ok((Pixels { width: w as u32, height: h as u32, rgba }, charge))
        })
    }))
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_keeps_the_two_origins_in_step() {
        assert_eq!(clip(-2, -1, 7, 5, 4), Some((0, 1, 3)));
        assert_eq!(clip(1, -2, 7, 5, 4), Some((3, 0, 2)));
        assert_eq!(clip(2, 0, 3, 2, 4), None);
        assert_eq!(intersection(-4, 6, 5), Some((0, 2)));
        assert_eq!(intersection(6, 1, 5), None);
    }

    #[test]
    fn native_views_return_the_full_allocation_unless_the_owner_released_it() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let c = rt.ctx();
                let result = c
                    .eval(
                        r#"JSON.stringify((() => {
                    const {Image} = __sk_std.image;
                    const {NativeBuffer, Arena} = __sk_std.memory;
                    const arena = new Arena();
                    const native = arena.alloc(16);
                    const old = new Uint8Array(native.buffer);
                    old[0] = 3;
                    const image = Image.wrap(new DataView(old.buffer, 4, 8), {width:2,height:1});
                    const pixels = image.pixels;
                    pixels[0] = 77;
                    const result = [old.length, native.freed, native.byteLength];
                    image.close();
                    image.close();
                    const back = new Uint8Array(native.buffer);
                    result.push(pixels.length, native.freed, back.length, back[0], back[4]);
                    const reset = Image.wrap(native, {width:2,height:2});
                    arena.reset();
                    const next = arena.alloc(16);
                    reset.pixels[0] = 9;
                    reset.close();
                    result.push(native.freed, new Uint8Array(next.buffer)[0]);
                    const freed = NativeBuffer.alloc(4);
                    const released = Image.wrap(freed, {width:1,height:1});
                    freed.free();
                    released.close();
                    result.push(freed.freed);
                    const full = NativeBuffer.alloc(4);
                    const moved = Image.wrap(full, {width:1,height:1}).toNativeBuffer();
                    result.push(moved === full, full.freed);
                    return result;
                })())"#,
                    )
                    .unwrap();
                assert_eq!(
                    c.read_string(result).unwrap(),
                    "[0,true,0,0,false,16,3,77,true,0,true,true,false]"
                );
            })
        })
    }

    #[test]
    fn rust_holders_prevent_wrap_without_detaching() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let c = rt.ctx();
                let v = c
                    .eval("globalThis.native = __sk_std.memory.NativeBuffer.alloc(4)")
                    .unwrap();
                // SAFETY: native is rooted by the global and this is its owning VM thread.
                let region = unsafe { memory::lend(rt.raw(), v.0) }.unwrap().unwrap();
                let held = memory::Held::new(region);
                let result = c
                    .eval(
                        r#"JSON.stringify([native, new Uint8Array(native.buffer)].map(source => {
                    try {
                        __sk_std.image.Image.wrap(source, {width:1,height:1});
                        return null;
                    } catch (e) { return [e.name, native.buffer.byteLength]; }
                }))"#,
                    )
                    .unwrap();
                assert_eq!(
                    c.read_string(result).unwrap(),
                    r#"[["InvalidStateError",4],["InvalidStateError",4]]"#
                );
                drop(held);
                let back = c.eval("globalThis.img = __sk_std.image.Image.wrap(native,{width:1,height:1}); img.close(); native.buffer").unwrap();
                assert_eq!(c.arraybuffer_info(back).unwrap().byte_length, 4);
            })
        })
    }

    #[test]
    fn wraps_move_the_original_allocation_and_detach_every_alias() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let c = rt.ctx();
                for expression in [
                    "new ArrayBuffer(16)",
                    "NativeBuffer.alloc(16)",
                    "new Arena().alloc(16)",
                ] {
                    let before = c
                        .eval(&format!(
                            r#"(() => {{
                        const {{NativeBuffer,Arena}}=__sk_std.memory;
                        globalThis.raw={expression};
                        globalThis.ab=raw.buffer ?? raw;
                        return ab;
                    }})()"#
                        ))
                        .unwrap();
                    let at = c.arraybuffer_info(before).unwrap().data as usize;
                    let after = c.eval(r#"(() => {
                        const img=__sk_std.image.Image.wrap(new DataView(ab,4,8),{width:2,height:1});
                        const view=img.pixels;
                        const out=img.toNativeBuffer();
                        if(ab.byteLength || view.length || img.width || raw.freed===false) throw 1;
                        return out.buffer;
                    })()"#).unwrap();
                    let info = c.arraybuffer_info(after).unwrap();
                    assert_eq!((info.data as usize, info.byte_length), (at + 4, 8));
                }
                let original = c
                    .eval(
                        "globalThis.native = __sk_std.memory.NativeBuffer.alloc(16); native.buffer",
                    )
                    .unwrap();
                let address = c.arraybuffer_info(original).unwrap().data;
                let pixels = c
                    .eval(
                        r#"(() => {
                    const {Image} = __sk_std.image;
                    const image = Image.wrap(native, {width:2,height:2});
                    if (!native.freed || native.byteLength !== 0) throw 1;
                    return image.pixels.buffer;
                })()"#,
                    )
                    .unwrap();
                assert_eq!(c.arraybuffer_info(pixels).unwrap().data, address);
                assert_ne!(c.arraybuffer_info(original).unwrap().detached, 0);
                let errors = c
                    .eval(
                        r#"JSON.stringify((()=>{
                  const {Image}=__sk_std.image;
                  const b=new ArrayBuffer(8,{maxByteLength:16});
                  const result=[];
                  for (const f of [
                    ()=>new Image(0,1),
                    ()=>new Image(16384,16384),
                    ()=>Image.wrap(b,{width:2,height:1}),
                    ()=>Image.wrap(new ArrayBuffer(7),{width:2,height:1}),
                  ]){
                    try {f();result.push(null)}catch(e){result.push(e.name)}
                  }
                  b.resize(16);
                  return [...result,b.byteLength];
                })())"#,
                    )
                    .unwrap();
                assert_eq!(
                    c.read_string(errors).unwrap(),
                    r#"["RangeError","RangeError","InvalidStateError","RangeError",16]"#
                );
            })
        })
    }
}
