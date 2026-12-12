import { type EncodableImageType, ImageDecoder, ImageEncoder } from "skathi:image";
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
      enlarge: await rejection(small.resize(3, 1)),
      unwritable: await rejection(ImageEncoder.encode(small, { type: String("image/svg+xml") as EncodableImageType })),
      closed: await rejection(decoded.resize(1, 1)),
      aborted: await waiting,
      abortedInfo: await waitingInfo,
      closedInfo: await rejection(unread.info()),
      freed: await rejection(Promise.resolve().then(() => new ImageDecoder({ data: file, type: "image/png" }))),
    },
  };
}
