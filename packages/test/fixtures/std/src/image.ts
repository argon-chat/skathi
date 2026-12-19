import { type EncodableImageType, Image, ImageDecoder, ImageEncoder } from "skathi:image";
import { NativeBuffer } from "skathi:memory";
import { dirs, fs, Path } from "skathi:fs";
import { h, nextTick, ref } from "@skathi-native/runtime";

const probe = ref({ memory: "", disk: "" });
let directory: string | undefined;

export function imageProbes() {
  if (!probe.value.memory) return [];
  return [
    h("img", { id: "memory-svg", src: probe.value.memory }),
    h("img", { id: "disk-svg", src: probe.value.disk }),
    h("img", { id: "project-svg", src: "/assets/svg/project.svg" }),
    h("svg", { id: "template-svg", width: "32", height: "16", viewBox: "0 0 2 1" }, [
      h("image", { href: "/assets/svg/green.svg", width: "2", height: "1" }),
    ]),
    h("div", { id: "mask-base", style: { backgroundColor: "#ffffff", width: "64px", height: "32px" } }, [
      h("div", {
        id: "svg-mask",
        style: {
          width: "64px",
          height: "32px",
          backgroundColor: "#0000ff",
          maskImage: `url("${probe.value.memory}")`,
          maskSize: "64px 32px",
          maskRepeat: "no-repeat",
        },
      }),
    ]),
  ];
}

export async function finishImage() {
  if (directory) await fs.remove(directory, { recursive: true });
  directory = undefined;
}

async function externalImageReads(png: Uint8Array) {
  const root = Path.join(dirs.cache, `svg-spec-${Date.now()}-${Math.random().toString(36).slice(2)}`);
  directory = root;
  const nested = Path.join(root, "docs");
  await fs.createDir(nested, { recursive: true });
  const photo = Path.join(root, "photo.png");
  const fileUrl = (path: string) => {
    const url = new URL("file:///");
    url.pathname = path.replaceAll("\\", "/");
    return url.href;
  };
  await fs.write(photo, png);
  const markup = (href: string) =>
    `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="1"><rect width="1" height="1" fill="red"/><image x="1" width="1" height="1" preserveAspectRatio="none" xlink:href="${href.replaceAll("&", "&amp;")}"/></svg>`;
  const xml = markup(fileUrl(photo));
  const svgFile = Path.join(nested, "image.svg");
  await fs.write(svgFile, markup("../photo.png"));
  probe.value = { memory: `data:image/svg+xml,${encodeURIComponent(xml)}`, disk: fileUrl(svgFile) };
  await nextTick();
  const bytes = new TextEncoder().encode(xml);
  const decoder = new ImageDecoder({ data: bytes, type: "image/svg+xml" });
  const frame = (await decoder.decode()).image;
  const pixels = (source: CanvasImageSource) => {
    const canvas = document.createElement("canvas") as HTMLCanvasElement;
    canvas.width = 2;
    canvas.height = 1;
    const cx = canvas.getContext("2d")!;
    cx.drawImage(source, 0, 0, 2, 1);
    return [...cx.getImageData(0, 0, 2, 1).data];
  };
  const dom = async (id: string) => {
    const image = document.querySelector(id) as HTMLImageElement;
    await image.decode();
    return pixels(image);
  };
  const load = async (url: string) => {
    const native = new (globalThis as unknown as { Image: new () => HTMLImageElement }).Image();
    native.src = url;
    await native.decode();
    return pixels(native);
  };
  const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/svg+xml" }));
  try {
    return {
      decoder: [...frame.pixels],
      image: await load(probe.value.memory),
      projectImage: await load("/assets/svg/project.svg"),
      bitmap: pixels(bitmap),
      dom: await dom("#memory-svg"),
      // RedJS Image strips "file:///" before reading the native path. Keep the Unix root slash.
      diskImage: await load(`file:///${svgFile.replaceAll("\\", "/")}`),
      cachedFile: await dom("#disk-svg"),
      project: await dom("#project-svg"),
      readable: (await fs.readBytes(photo)).length === png.length,
    };
  } finally {
    frame.close();
    decoder.close();
    bitmap.close();
  }
}

// Values a premultiplied canvas gives back unchanged.
const PIXELS = [255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 0, 0, 0, 0];
const CHECKER = Array.from({ length: 8 }, (_, i) => PIXELS.slice((i % 4) * 4, (i % 4) * 4 + 4)).flat();

const rejection = (promise: Promise<unknown>): Promise<string> =>
  promise.then(
    () => "ok",
    (e: unknown) => (e instanceof Error || e instanceof DOMException ? e.name : String(e)),
  );

async function pixelOps() {
  const raw = new ArrayBuffer(16);
  const bytes = new Uint8Array(raw, 4, 12);
  bytes.set([0, 0, 255, 255, 99, 99, 99, 99, 255, 0, 0, 255]);
  const source = Image.wrap(new DataView(raw, 4, 12), { width: 1, height: 2, bytesPerRow: 8, format: "bgra8" });
  const atlas = new Image(2, 2);
  const initial = [...atlas.pixels];
  const rect = { sx: 0, sy: -1, sw: 2, sh: 3, dx: 1, dy: -1 };
  atlas.blit(source, rect);
  const clipped = [...atlas.pixels];
  const beforeCrop = atlas.pixels;
  const cropping = atlas.crop(1, -1, 4, 3);
  const cropBusy = rejection(Promise.resolve().then(() => atlas.pixels));
  const tile = await cropping;
  const rows = new Image(1, 3);
  rows.pixels.set([1, 0, 0, 255, 2, 0, 0, 255, 3, 0, 0, 255]);
  rows.blit(rows, { sx: 0, sy: 0, sw: 1, sh: 2, dx: 0, dy: 1 });
  const shifted = [rows.pixels[0], rows.pixels[4], rows.pixels[8]];
  const lender = NativeBuffer.alloc(4);
  const loan = Image.wrap(lender, { width: 1, height: 1 });
  loan.pixels.set([1, 2, 3, 255]);
  const pending = loan.crop(0, 0, 1, 1);
  loan.close();
  const during = lender.freed;
  const cropped = await pending;
  new Uint8Array(lender.buffer)[0] = 42;
  const empty = await atlas.crop(7, 7, 1, 1);
  const rgba = new ArrayBuffer(4);
  new Uint8Array(rgba).set([1, 2, 3, 255]);
  const transferred = Image.wrap(rgba.transfer(), { width: 1, height: 1 });
  const old = transferred.pixels;
  const first = old[0];
  transferred.close();
  const big = await source.resize(2, 2, { filter: "nearest" });
  const smooth = await tile.resize(1, 3, { filter: "linear" });
  const lanczos = await tile.resize(1, 3, { filter: "lanczos3" });
  const png = ImageEncoder.encode(source, { type: "image/png" });
  const busy = [
    rejection(Promise.resolve().then(() => atlas.blit(source, rect))),
    rejection(Promise.resolve().then(() => source.blit(atlas, rect))),
    rejection(source.crop(0, 0, 1, 1)),
  ];
  const decoded = (await new ImageDecoder({ data: await png, type: "image/png" }).decode()).image;
  const native = source.toNativeBuffer();
  const wrapped = Image.wrap(native, { width: 1, height: 2, bytesPerRow: 8, format: "bgra8" });
  const bitmap = wrapped.toImageBitmap();
  const context = new OffscreenCanvas(1, 2).getContext("2d");
  context?.drawImage(bitmap, 0, 0);
  const copy = Image.fromPixels(1, 2, tile.pixels);
  tile.pixels.fill(0);
  big.blit(big, { sx: 0, sy: 0, sw: 2, sh: 1, dx: 0, dy: 1 });
  return {
    transfer: [rgba.byteLength, first, old.length, empty.width, empty.pixels.length],
    initial,
    clipped,
    copied: [...copy.pixels],
    tile: [tile.width, tile.height],
    enlarged: [big.width, big.height, ...big.pixels],
    smooth: [...smooth.pixels.slice(4, 8)],
    lanczos: [...lanczos.pixels.slice(4, 8)],
    shifted,
    crop: [beforeCrop.length, await cropBusy, atlas.pixels.length],
    loan: [during, lender.freed, lender.byteLength, cropped.pixels[0], new Uint8Array(lender.buffer)[0]],
    handoff: [bytes.length, native.freed, source.width, wrapped.width, native.byteLength],
    decoded: [...decoded.pixels],
    bitmap: context && [...context.getImageData(0, 0, 1, 2).data],
    busy: await Promise.all(busy),
    invalid: await Promise.all([
      rejection(copy.crop(0, 0, -1, 2)),
      rejection(Promise.resolve().then(() => atlas.blit(copy, { ...rect, sw: 0 }))),
      rejection(Promise.resolve().then(() => Image.wrap(new ArrayBuffer(11), { width: 1, height: 2, bytesPerRow: 8 }))),
    ]),
  };
}

export async function image() {
  const painted = new OffscreenCanvas(4, 2);
  const paint = painted.getContext("2d");
  if (!paint) throw new Error("no 2D context");
  const data = paint.createImageData(4, 2);
  data.data.set(CHECKER);
  paint.putImageData(data, 0, 0);
  const source = await createImageBitmap(painted);
  const png = await ImageEncoder.encode(source, { type: "image/png" });

  const streamed = new ImageDecoder({ data: new Blob([png]).stream(), type: "image/png" });
  const completeBefore = streamed.complete;
  const info = await streamed.info();
  await streamed.tracks.ready;
  const { image: decoded, complete } = await streamed.decode();
  const pixels = [...decoded.pixels];

  const file = NativeBuffer.alloc(png.byteLength);
  new Uint8Array(file.buffer).set(png);
  const fromNative = new ImageDecoder({ data: file, type: "IMAGE/PNG" });
  file.free();
  const thumb = (await fromNative.decode({ maxSide: 2 })).image;

  const small = await decoded.resize(2, 1);
  const jpeg = await ImageEncoder.encode(small, { type: "image/jpeg", quality: 0.5 });
  const fromJpeg = (await new ImageDecoder({ data: jpeg, type: "image/jpeg" }).decode()).image;

  const bitmap = decoded.toImageBitmap();
  const canvas = new OffscreenCanvas(4, 2);
  const context = canvas.getContext("2d");
  context?.drawImage(bitmap, 0, 0);
  const drawn = context ? [...context.getImageData(0, 0, 1, 1).data] : [];

  const qoi = await ImageEncoder.encode(source, { type: "image/qoi" });
  const fromQoi = (await new ImageDecoder({ data: qoi, type: "image/qoi" }).decode()).image;
  const svg = new TextEncoder().encode(
    '<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="1" height="1" fill="#f00"/><rect x="1" width="1" height="1" fill="#00f"/></svg>',
  );
  const fromSvg = (await new ImageDecoder({ data: svg, type: "image/svg+xml" }).decode()).image;
  const externalReads = await externalImageReads(png);

  const unread = new ImageDecoder({ data: new Blob([png]).stream(), type: "image/png" });
  const waiting = rejection(unread.decode());
  const waitingInfo = rejection(unread.info());
  unread.close();

  return {
    info,
    pixelOps: await pixelOps(),
    externalReads,
    streamed: [completeBefore, streamed.complete, streamed.type, streamed.tracks.frameCount, streamed.tracks.animated],
    decoded: [decoded.width === 0, complete, pixels.length, pixels.join() === CHECKER.join()],
    thumb: [thumb.width, thumb.height, fromNative.type],
    small: [small.width, small.height, small.pixels.length],
    jpeg: [jpeg[0], jpeg[1], fromJpeg.width, fromJpeg.height],
    bitmap: [bitmap.width, bitmap.height, drawn.join()],
    more: [
      await ImageDecoder.isTypeSupported("IMAGE/SVG+XML"),
      [...fromQoi.pixels].join() === CHECKER.join(),
      [...fromSvg.pixels].join(),
    ],
    supported: [
      await ImageDecoder.isTypeSupported("image/gif"),
      await ImageDecoder.isTypeSupported("image/avif"),
      ImageEncoder.isTypeSupported("image/webp"),
      ImageEncoder.isTypeSupported("image/gif"),
    ],
    errors: {
      truncated: await rejection(new ImageDecoder({ data: png.slice(0, 40), type: "image/png" }).decode()),
      wrongType: await rejection(new ImageDecoder({ data: png, type: "image/jpeg" }).decode()),
      noFrame: await rejection(new ImageDecoder({ data: png, type: "image/png" }).decode({ frameIndex: 1 })),
      oversized: await rejection(small.resize(16385, 1)),
      unwritable: await rejection(ImageEncoder.encode(small, { type: String("image/svg+xml") as EncodableImageType })),
      closed: await rejection(decoded.resize(1, 1)),
      aborted: await waiting,
      abortedInfo: await waitingInfo,
      closedInfo: await rejection(unread.info()),
      freed: await rejection(Promise.resolve().then(() => new ImageDecoder({ data: file, type: "image/png" }))),
    },
  };
}
