import { NO, OK, importLine, section, type Module } from "./shared";

const SAME_EVERYWHERE =
  "The codecs are the same Rust code on every platform, so a file decodes to the same pixels on Windows, macOS and Linux.";

const LIMITS =
  "A file is untrusted input. Images up to 16384 pixels a side and 67,108,864 pixels in all are decoded; the dimensions are checked before the pixels are allocated, so a file that claims more fails with `EncodingError` instead of taking the memory. Data longer than 256 MiB is refused.";

const IN_WORKER: Module = {
  worker: true,
  workerNote: "There decoding and encoding run on the same task threads as on the page and settle in the worker.",
};

export const image = section("skathi:image", IN_WORKER, [
  {
    slug: "image",
    name: "Image",
    kind: "class",
    summary: "Writable pixels in native memory, available to JavaScript without a copy.",
    syntax: `${importLine("skathi:image", "Image")}

new Image(width: number, height: number)
Image.fromPixels(width: number, height: number, data: BufferSource | NativeBuffer): Image
Image.wrap(data: BufferSource | NativeBuffer, layout: {
  width: number, height: number, bytesPerRow?: number, format?: "rgba8" | "bgra8"
}): Image

readonly image.width: number
readonly image.height: number
readonly image.bytesPerRow: number
readonly image.format: "rgba8" | "bgra8"
readonly image.pixels: Uint8Array
image.blit(source: Image, rect: { sx: number, sy: number, sw: number, sh: number, dx: number, dy: number }): void
image.crop(x: number, y: number, width: number, height: number): Promise<Image>
image.resize(width: number, height: number, options?: { filter?: "nearest" | "linear" | "lanczos3" }): Promise<Image>
image.toNativeBuffer(): NativeBuffer
image.toImageBitmap(): ImageBitmap
image.close(): void`,
    values: [
      {
        value: "new Image(width, height)",
        status: OK,
        note: "Allocates transparent black RGBA8 pixels. Import `Image` from `skathi:image` to distinguish it from the global HTML image constructor.",
      },
      {
        value: "Image.fromPixels()",
        status: OK,
        note: "Copies tightly packed RGBA8 bytes. The caller keeps the original buffer.",
      },
      {
        value: "Image.wrap()",
        status: OK,
        note: "Wraps a fixed ArrayBuffer or NativeBuffer without copying. A view selects its byte range. All old views detach. A NativeBuffer, including one from an Arena, reads as freed until the image closes.",
      },
      {
        value: "pixels",
        status: OK,
        note: "A writable view in row order with straight alpha. The first byte of pixel (x, y) is at `y * image.bytesPerRow + x * 4`. The default stride is `width * 4`. Wrapped BGRA8 data keeps its original order and padding.",
      },
      {
        value: "blit(source, rect)",
        status: OK,
        note: "Copies the rectangle at (sx, sy) of size sw × sh to (dx, dy), clipping both ends without blending or scaling. Overlap within one image is safe.",
      },
      {
        value: "crop(x, y, width, height)",
        status: OK,
        note: "Copies the intersection on a worker and returns a separate, tightly packed RGBA8 image. A completely disjoint rectangle returns an empty, closed image.",
      },
      {
        value: "resize(width, height, options)",
        status: OK,
        note: "Enlarges or reduces either dimension on a worker. Choose `nearest` for exact pixel colours or `linear` for smooth interpolation. The default is `lanczos3`. Both smooth filters weight colours by alpha.",
      },
      {
        value: "toNativeBuffer()",
        status: OK,
        note: "Closes the image and returns its storage, including padding, without copying. A whole NativeBuffer returns to its original owner. Transferring a subview creates a new NativeBuffer for that range and leaves the original detached.",
      },
      {
        value: "toImageBitmap()",
        status: OK,
        note: "Closes the image and returns a bitmap for `drawImage()` or WebGPU. Padded rows and BGRA8 are converted automatically. Unavailable in isolates.",
      },
      {
        value: "close()",
        status: OK,
        note: "Detaches `pixels` and releases the storage. A wrapped NativeBuffer gets its full allocation back after the last worker finishes, unless you freed it or reset its Arena. Read `buffer` again to get the new view. Width and height become zero.",
      },
    ],
    notes: [
      "While a crop, resize or encode is reading an image, previous pixel views detach. Accessing `pixels`, blitting in either direction, cropping or transferring ownership fails with `InvalidStateError`. Read `pixels` again after all readers finish.",
      "`pixels.buffer.transfer()` moves the memory out and closes the image. A wrapped NativeBuffer stays detached in this case.",
      SAME_EVERYWHERE,
    ],
    edgeCases: [
      "Use positive integer dimensions up to 16,384 per side and 67,108,864 pixels in total. Isolates allow up to 4,096 per side within their memory budget. Invalid sizes and nonpositive rectangle sizes give `RangeError`.",
      "A stride below `width * 4` or a buffer shorter than `bytesPerRow * (height - 1) + width * 4` gives `RangeError`. Shared, resizable and pinned buffers cannot be transferred.",
      "Operations on a closed image fail with `InvalidStateError`.",
    ],
    examples: [
      {
        title: "Enlarge a tile from a sprite sheet",
        lang: "ts",
        code: `import { Image } from "skathi:image";

const sheet = Image.wrap(readback, { width: 48, height: 32, bytesPerRow: 256 });
const tile = await sheet.crop(16, 0, 16, 16);
sheet.close();
const preview = await tile.resize(128, 128, { filter: "nearest" });
tile.close();
const bytes = preview.toNativeBuffer();`,
      },
      {
        title: "A thumbnail from a picked file",
        lang: "ts",
        code: `import { ImageDecoder, ImageEncoder } from "skathi:image";

export async function thumbnail(file: File): Promise<Uint8Array> {
  const decoder = new ImageDecoder({ data: file.stream(), type: file.type });
  const { image } = await decoder.decode({ maxSide: 256 });
  decoder.close();
  try {
    return await ImageEncoder.encode(image, { type: "image/jpeg", quality: 0.8 });
  } finally {
    image.close();
  }
}`,
      },
      {
        title: "Read a pixel",
        lang: "ts",
        code: `const { image } = await decoder.decode();
const at = (y * image.width + x) * 4;
const [r, g, b, a] = image.pixels.subarray(at, at + 4);`,
      },
    ],
    related: ["image-decoder", "image-encoder", "native-buffer"],
  },
  {
    slug: "image-decoder",
    name: "ImageDecoder",
    kind: "class",
    summary:
      "Decodes PNG, JPEG, WebP, GIF, BMP, ICO, TIFF, SVG and more on worker threads, frame by frame, in the shape of WebCodecs' `ImageDecoder`.",
    syntax: `${importLine("skathi:image", "ImageDecoder")}

new ImageDecoder(init: { data: BufferSource | NativeBuffer | ReadableStream<Uint8Array>; type: string })
static ImageDecoder.isTypeSupported(type: string): Promise<boolean>

readonly decoder.type: string
readonly decoder.complete: boolean
readonly decoder.tracks: { readonly frameCount: number; readonly animated: boolean; readonly ready: Promise<void> }
decoder.info(): Promise<ImageInfo>  // { width, height, orientation }
decoder.decode(options?: { frameIndex?: number; maxSide?: number }): Promise<{ image: Image; complete: boolean }>
decoder.close(): void`,
    params: [
      {
        name: "init.data",
        type: "BufferSource | NativeBuffer | ReadableStream<Uint8Array>",
        description:
          "The file. Bytes are copied when the decoder is made, so the source can be reused or freed at once; a stream is read to its end, and decoding waits for it.",
      },
      {
        name: "init.type",
        type: "string",
        description:
          "The file's MIME type, which picks the decoder: one of the types below, or an alias listed with it. The bytes are not sniffed.",
      },
      {
        name: "options.frameIndex",
        type: "number",
        description: "The frame of an animation. A still image has frame 0 only.",
        optional: true,
        default: "0",
      },
      {
        name: "options.maxSide",
        type: "number",
        description:
          "Decodes a copy no larger than this on its longer side, with the aspect ratio kept. A smaller image is returned as it is.",
        optional: true,
      },
    ],
    values: [
      { value: "image/png", status: OK, note: "Including APNG animations." },
      { value: "image/jpeg", status: OK, note: "Baseline and progressive." },
      { value: "image/webp", status: OK, note: "Lossy, lossless and animated." },
      { value: "image/gif", status: OK, note: "Every frame, composited onto the canvas as a browser shows it." },
      { value: "image/bmp", status: OK },
      {
        value: "image/x-icon",
        status: OK,
        note: "Alias `image/vnd.microsoft.icon`. One image of the icon: the one with the most bits per pixel, then the largest; of equals, the last listed. A `.cur` cursor reads the same way.",
      },
      { value: "image/tiff", status: OK, note: "The first page. 16-bit samples are reduced to 8 bits." },
      {
        value: "image/x-portable-anymap",
        status: OK,
        note: "Aliases `image/x-portable-bitmap`, `image/x-portable-graymap` and `image/x-portable-pixmap`: PBM, PGM, PPM and PAM, binary or text.",
      },
      {
        value: "image/svg+xml",
        status: OK,
        note: "Drawn at the SVG's own `width` and `height` (its `viewBox`, or 100 × 100, without them), or straight at the smaller `maxSide` size, and at most 8192 pixels a side. Text is drawn in the system fonts, as `<img>` draws it. One frame; animation is not run.",
      },
      { value: "image/qoi", status: OK },
      { value: "image/x-tga", status: OK, note: "Alias `image/x-targa`." },
      {
        value: "image/vnd.radiance",
        status: OK,
        note: "Radiance HDR. Values are scaled 0 to 1 onto 0 to 255 with no tone mapping: anything brighter than 1 is clipped to white.",
      },
      { value: "image/x-farbfeld", status: OK, note: "16-bit samples are reduced to 8 bits." },
      {
        value: "image/vnd-ms.dds",
        status: OK,
        note: "Alias `image/vnd.ms-dds`. DXT1, DXT3 and DXT5 (BC1 to BC3) textures whose sides are multiples of 4; the top mip level only.",
      },
      { value: "image/avif", status: NO, note: "Not decoded: `isTypeSupported()` resolves `false`." },
      {
        value: "info()",
        status: OK,
        since: "0.10.0",
        note: "Reads the full-resolution display size and EXIF orientation on a worker, before decoding any frame. Orientations 5 through 8 swap the width and height. The orientation is 1 when absent. A stream supplies its metadata once it ends.",
      },
      {
        value: "tracks",
        status: OK,
        note: "Counting the frames starts on first access, on a worker. `frameCount` and `animated` are 0 and `false` until `ready` resolves.",
      },
      {
        value: "complete",
        status: OK,
        note: "Whether all of the data is in: at once for bytes, at the end of a stream.",
      },
      {
        value: "close()",
        status: OK,
        note: "Rejects every decode still waiting with `AbortError`, cancels a stream that is still being read and lets go of the data.",
      },
    ],
    notes: [
      "Decoding runs on worker threads, never on the thread that runs your code and draws the window, so even a large photo does not stall a frame. The promise settles in a later frame.",
      "A photo and each composited APNG or animated WebP frame are turned upright by their EXIF orientation. Decode at full size to get the dimensions returned by `info()`.",
      "The decoded image is straight RGBA8 in native memory: a 16-bit PNG is reduced to 8 bits, and a grayscale or palette image is expanded.",
      "Decoding frame N of an animation decodes the frames before it too, since each one is drawn over the last. To show every frame, decode them in order.",
      "Unlike WebCodecs, `decode()` resolves with an [`Image`](/std/image/) instead of a `VideoFrame`, and `tracks` is the one track an image file has.",
      LIMITS,
      "An animation is decoded up to 4,294,967,296 composited pixels (frames times the pixels of the canvas); counting or decoding past that fails with `EncodingError`.",
      SAME_EVERYWHERE,
    ],
    edgeCases: [
      "The constructor throws a `TypeError` without an init object, a type or data, or for empty data; `NotSupportedError` for a type not listed above; a `RangeError` for more than 256 MiB of bytes; and `InvalidStateError` for a freed `NativeBuffer`.",
      "`info()` rejects with `EncodingError` for unreadable headers or dimensions over the limits. A failed stream passes on its own error. Closing a pending request rejects it with `AbortError`, and calling `info()` on a closed decoder rejects with `InvalidStateError`.",
      "`decode()` rejects with `EncodingError` for a truncated or corrupt file, one that is not of its declared type, or one over the limits; with a `RangeError` for a `frameIndex` past the last frame or a `maxSide` of 0; with the stream's own error if the stream fails; and with `InvalidStateError` after `close()`.",
    ],
    examples: [
      {
        title: "Reserve space for a photo",
        lang: "ts",
        code: `import { ImageDecoder } from "skathi:image";

export async function aspectRatio(file: File): Promise<number> {
  const decoder = new ImageDecoder({ data: file.stream(), type: file.type });
  try {
    const { width, height } = await decoder.info();
    return width / height;
  } finally {
    decoder.close();
  }
}`,
      },
      {
        title: "Every frame of a GIF",
        lang: "ts",
        code: `import { ImageDecoder, type Image } from "skathi:image";

const bytes = new Uint8Array(await (await fetch("spinner.gif")).arrayBuffer());
const decoder = new ImageDecoder({ data: bytes, type: "image/gif" });
await decoder.tracks.ready;
const frames: Image[] = [];
for (let i = 0; i < decoder.tracks.frameCount; i++) {
  frames.push((await decoder.decode({ frameIndex: i })).image);
}
decoder.close();`,
      },
    ],
    related: ["image", "image-encoder"],
  },
  {
    slug: "image-encoder",
    name: "ImageEncoder",
    kind: "class",
    summary:
      "Encodes an `Image` or an `ImageBitmap` to a PNG, JPEG, WebP, GIF, ICO, TIFF or other image file on a worker thread.",
    syntax: `${importLine("skathi:image", "ImageEncoder")}

static ImageEncoder.encode(image: Image | ImageBitmap, options: { type: EncodableImageType; quality?: number }): Promise<Uint8Array>
static ImageEncoder.isTypeSupported(type: string): boolean`,
    params: [
      { name: "image", type: "Image | ImageBitmap", description: "The pixels to write." },
      {
        name: "options.type",
        type: "EncodableImageType",
        description: "One of the types below. The aliases `ImageDecoder` takes work here too and write the same file.",
      },
      {
        name: "options.quality",
        type: "number",
        description: "From 0 to 1, for JPEG only.",
        optional: true,
        default: "0.92",
      },
    ],
    values: [
      { value: "image/png", status: OK, note: "Lossless, with alpha." },
      {
        value: "image/jpeg",
        status: OK,
        note: "No alpha: translucent pixels are composited onto black first, as `canvas.toBlob()` does.",
      },
      { value: "image/webp", status: OK, note: "Lossless only, with alpha; `quality` is ignored." },
      {
        value: "image/gif",
        status: OK,
        note: "One frame. Up to 256 colours are kept exactly; more are reduced to a palette of 256. Alpha is all or nothing: a pixel with any opacity becomes opaque.",
      },
      {
        value: "image/x-icon",
        status: OK,
        note: "One image, with alpha, up to 256 pixels a side; a larger one rejects with `EncodingError`, so resize it first.",
      },
      { value: "image/bmp", status: OK, note: "32 bits per pixel, with alpha." },
      { value: "image/qoi", status: OK, note: "Lossless, with alpha." },
      { value: "image/tiff", status: OK, note: "Uncompressed, with alpha." },
      { value: "image/x-tga", status: OK, note: "With alpha." },
      {
        value: "image/x-portable-anymap",
        status: OK,
        note: "A binary PAM (`P7`, `RGB_ALPHA`), which keeps alpha; PPM has none. Readers that take only PBM, PGM and PPM do not open it.",
      },
      { value: "image/x-farbfeld", status: OK, note: "With alpha; each 8-bit sample is widened to 16 bits." },
      {
        value: "image/vnd.radiance",
        status: OK,
        note: "No alpha, which is dropped. The 8-bit values are written as 0 to 1, with no conversion to linear light, so the file holds nothing brighter than white.",
      },
      {
        value: "image/svg+xml",
        status: NO,
        note: "Decoded but not encoded: `encode()` rejects with `NotSupportedError`.",
      },
      { value: "image/vnd-ms.dds", status: NO, note: "Decoded but not encoded." },
    ],
    notes: [
      "PNG, JPEG and WebP use the encoder `canvas.toBlob()` and `OffscreenCanvas.convertToBlob()` use, run on a worker thread and without a canvas.",
      "Each type writes a single image: an animated GIF or an icon of several sizes is not made here.",
      "The file comes back as a `Uint8Array` over native memory, without a copy.",
      "An `Image` is encoded in place: its `pixels` are detached until the promise settles. An `ImageBitmap` is copied first and can be used meanwhile.",
      "There is no web standard for encoding an image without a canvas, so the name is Skathi's own.",
      SAME_EVERYWHERE,
    ],
    edgeCases: [
      "`encode()` rejects with `NotSupportedError` for a type it does not write, `EncodingError` for an icon over 256 pixels a side, a `RangeError` for a `quality` outside 0 to 1, a `TypeError` for a source that is not an image, and `InvalidStateError` for a closed `Image` or `ImageBitmap`.",
    ],
    examples: [
      {
        title: "Save a screenshot of a canvas as PNG",
        lang: "ts",
        code: `import { ImageEncoder } from "skathi:image";

const bitmap = await createImageBitmap(canvas);
const png = await ImageEncoder.encode(bitmap, { type: "image/png" });
bitmap.close();`,
      },
    ],
    related: ["image", "image-decoder"],
  },
]);
