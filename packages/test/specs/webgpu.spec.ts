import { afterAll, expect } from "bun:test";
import { launch } from "../src/index";
import { requires, webgpu, videoBridge } from "./_capabilities";

const app = await launch({
  app: "packages/test/fixtures/events/src/main.ts",
  window: [480, 320],
  label: "webgpu",
});
afterAll(async () => {
  await app.close();
});

const T = 60_000;
const missing = await webgpu();

requires(missing ?? (await videoBridge()))(
  "a decoded video and its retained VideoFrame copy the same media pixels",
  async () => {
    const clip = await Bun.file(new URL("../fixtures/paint-only/src/clip-tiny.mp4", import.meta.url)).arrayBuffer();
    const src = "data:video/mp4;base64," + Buffer.from(clip).toString("base64");
    const result = await inPage(`
    const d = await (await navigator.gpu.requestAdapter()).requestDevice();
    const video = document.createElement('video');
    video.muted = true;
    video.style.width = '80px'; video.style.height = '45px';
    document.body.appendChild(video);
    try {
      video.src = ${JSON.stringify(src)};
      await video.play();
      let frame;
      for (let i=0;i<160 && !frame;i++) {
        try { frame = new VideoFrame(video); }
        catch(e) { if (e.name !== 'InvalidStateError') throw e; await new Promise(r=>setTimeout(r,50)); }
      }
      if (!frame) throw Error('decoder supplied no frame, readyState='+video.readyState);
      video.pause();
      const snap = frame.clone(); frame.close();
      const size = [snap.codedWidth,snap.codedHeight];
      const tex = d.createTexture({format:'rgba8unorm',size:[3,1],
        usage:GPUTextureUsage.COPY_DST|GPUTextureUsage.COPY_SRC|GPUTextureUsage.RENDER_ATTACHMENT});
      d.pushErrorScope('validation');
      d.queue.copyExternalImageToTexture({source:video,origin:[2,2]},{texture:tex},[1,1]);
      let draw;
      try {
        const picture = d.importExternalTexture({source:video});
        const shader = d.createShaderModule({code:
          '@group(0) @binding(0) var picture:texture_external;' +
          '@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {' +
          'let xy=array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3));return vec4f(xy[i],0,1);}' +
          '@fragment fn fs()->@location(0) vec4f {return textureLoad(picture,vec2u(2,2));}'});
        const pipeline=d.createRenderPipeline({layout:'auto',vertex:{module:shader,entryPoint:'vs'},
          fragment:{module:shader,entryPoint:'fs',targets:[{format:'rgba8unorm'}]}});
        const group=d.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:[{binding:0,resource:picture}]});
        draw=()=>{
          const enc=d.createCommandEncoder(), pass=enc.beginRenderPass({colorAttachments:[
            {view:tex.createView(),loadOp:'load',storeOp:'store'}]});
          pass.setPipeline(pipeline); pass.setBindGroup(0,group); pass.setScissorRect(2,0,1,1);
          pass.draw(3); pass.end(); d.queue.submit([enc.finish()]);
        };
        draw();
      } catch(e) { if(e.name!=='NotSupportedError') throw e; }
      video.src = '';
      try { new VideoFrame(video); throw Error('reused a frame from the previous source'); }
      catch(e) { if(e.name!=='InvalidStateError') throw e; }
      video.remove();
      d.queue.copyExternalImageToTexture({source:snap,origin:[2,2]},{texture:tex,origin:[1,0]},[1,1]);
      let imported = false;
      try { imported = d.importExternalTexture({source:snap}) instanceof GPUExternalTexture; }
      catch(e) { if(e.name !== 'NotSupportedError') throw e; }
      const out=d.createBuffer({size:256,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ});
      const cmd=d.createCommandEncoder();
      cmd.copyTextureToBuffer({texture:tex},{buffer:out,bytesPerRow:256},[3,1]); d.queue.submit([cmd.finish()]);
      const error = await d.popErrorScope(); if(error) throw Error(error.message);
      await out.mapAsync(GPUMapMode.READ);
      const bytes = new Uint8Array(out.getMappedRange()).slice(0,12); out.unmap(); snap.close();
      if(draw) {
        await new Promise(r=>setTimeout(r,0));
        d.pushErrorScope('validation'); draw();
        if(!(await d.popErrorScope() instanceof GPUValidationError)) throw Error('element import did not expire');
      }
      return {size, imported, elementImported:!!draw,
        matching:bytes.slice(0,4).every((v,i)=>Math.abs(v-bytes[4+i])<=3 && (!draw || Math.abs(v-bytes[8+i])<=3)),
        decoded:bytes[0]>60 && bytes[0]<150 && bytes[3]===255 ? true : Array.from(bytes)};
    } finally { video.pause(); video.remove(); d.destroy(); }
  `);
    expect(result).toEqual({
      ok: {
        size: [160, 90],
        imported: process.platform !== "linux",
        elementImported: process.platform !== "linux",
        matching: true,
        decoded: true,
      },
    });
  },
  T,
);

async function inPage(body: string): Promise<unknown> {
  await app.eval(
    `globalThis.__gpu = undefined; (async () => { ${body} })().then(` +
      `v => { globalThis.__gpu = JSON.stringify({ ok: v }); }, ` +
      `e => { globalThis.__gpu = JSON.stringify({ err: (e && e.name) + ': ' + (e && e.message) }); }); 'started'`,
  );
  const until = Date.now() + 20_000;
  while (Date.now() < until) {
    const raw = await app.eval("globalThis.__gpu === undefined ? '' : globalThis.__gpu");
    if (raw) return JSON.parse(String(raw));
    await Bun.sleep(50);
  }
  throw new Error("the page body never settled");
}

requires(missing ?? (await webgpu({ timestamps: true })))(
  "a canvas draws through a render bundle and indirect draws, with occlusion and timestamp queries",
  async () => {
    const got = await inPage(`
    const adapter = await navigator.gpu.requestAdapter();
    const timestamps = adapter.features.has('timestamp-query');
    const d = await adapter.requestDevice({ requiredFeatures: timestamps ? ['timestamp-query'] : [] });
    const canvas = document.createElement('canvas');
    canvas.width = 8; canvas.height = 8;
    const context = canvas.getContext('webgpu');
    context.configure({ device: d, format: 'rgba8unorm', alphaMode: 'opaque',
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC });
    const module = d.createShaderModule({ code: \`
      struct V { @builtin(position) p: vec4f, @location(0) c: vec4f }
      @vertex fn vs(@location(0) p: vec2f, @location(1) c: vec4f) -> V { return V(vec4f(p, 0, 1), c); }
      @fragment fn fs(v: V) -> @location(0) vec4f { return v.c; }\` });
    const pipeline = await d.createRenderPipelineAsync({ layout: 'auto',
      vertex: { module, buffers: [
        { arrayStride: 8, attributes: [{ shaderLocation: 0, offset: 0, format: 'float32x2' }] },
        { arrayStride: 4, attributes: [{ shaderLocation: 1, offset: 0, format: 'unorm8x4' }] }] },
      fragment: { module, targets: [{ format: 'rgba8unorm' }] } });
    const buffer = (usage, data) => {
      const b = d.createBuffer({ size: data.byteLength, usage: usage | GPUBufferUsage.COPY_DST });
      d.queue.writeBuffer(b, 0, data); return b;
    };
    const RED = [255, 0, 0, 255], GREEN = [0, 255, 0, 255];
    const positions = buffer(GPUBufferUsage.VERTEX, new Float32Array([-1,-1, 0,-1, -1,1, 0,-1, 0,1, -1,1, 0,-1, 1,-1, 0,1]));
    const colors = buffer(GPUBufferUsage.VERTEX, new Uint8Array([...Array(6).fill(RED).flat(), ...Array(3).fill(GREEN).flat()]));
    const indices = buffer(GPUBufferUsage.INDEX, new Uint16Array([0, 1, 2, 0]));
    const args = new Uint32Array(10); args.set([6, 1, 0, 0], 0); args.set([3, 1, 0, 6, 0], 4);
    const indirect = buffer(GPUBufferUsage.INDIRECT, args);

    const recorder = d.createRenderBundleEncoder({ colorFormats: ['rgba8unorm'], label: 'left half' });
    recorder.setPipeline(pipeline); recorder.setVertexBuffer(0, positions); recorder.setVertexBuffer(1, colors);
    recorder.drawIndirect(indirect, 0);
    const bundle = recorder.finish();

    const occlusion = d.createQuerySet({ type: 'occlusion', count: 2 });
    const times = timestamps ? d.createQuerySet({ type: 'timestamp', count: 2 }) : undefined;
    const target = context.getCurrentTexture();
    const encoder = d.createCommandEncoder();
    encoder.pushDebugGroup('frame');
    const pass = encoder.beginRenderPass({
      colorAttachments: [{ view: target.createView(), loadOp: 'clear', storeOp: 'store', clearValue: [0, 0, 1, 1] }],
      occlusionQuerySet: occlusion,
      ...(times ? { timestampWrites: { querySet: times, beginningOfPassWriteIndex: 0, endOfPassWriteIndex: 1 } } : {}),
    });
    pass.executeBundles([bundle]);
    pass.setPipeline(pipeline); pass.setVertexBuffer(0, positions); pass.setVertexBuffer(1, colors);
    pass.setIndexBuffer(indices, 'uint16');
    pass.beginOcclusionQuery(0); pass.drawIndexedIndirect(indirect, 16); pass.endOcclusionQuery();
    pass.beginOcclusionQuery(1); pass.endOcclusionQuery();
    pass.end();
    encoder.popDebugGroup();
    const pixels = d.createBuffer({ size: 256 * 8, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
    encoder.copyTextureToBuffer({ texture: target }, { buffer: pixels, bytesPerRow: 256 }, [8, 8]);
    const queries = (set, count) => {
      const resolved = d.createBuffer({ size: 8 * count, usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC });
      const read = d.createBuffer({ size: 8 * count, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      encoder.resolveQuerySet(set, 0, count, resolved, 0);
      encoder.copyBufferToBuffer(resolved, 0, read, 0, 8 * count);
      return read;
    };
    const occluded = queries(occlusion, 2);
    const timed = times && queries(times, 2);
    d.pushErrorScope('validation');
    d.queue.submit([encoder.finish()]);
    const error = await d.popErrorScope();
    await Promise.all([pixels, occluded, timed].filter(Boolean).map(b => b.mapAsync(GPUMapMode.READ)));
    const rgba = new Uint8Array(pixels.getMappedRange());
    const pixel = (x, y) => Array.from(rgba.slice(y * 256 + x * 4, y * 256 + x * 4 + 4)).join();
    const [drawn, empty] = new BigUint64Array(occluded.getMappedRange());
    const [begin, end] = timed ? new BigUint64Array(timed.getMappedRange()) : [0n, 0n];
    return {
      error: error && error.message,
      left: pixel(1, 3), triangle: pixel(4, 7), clear: pixel(7, 0),
      label: bundle.label === '' && recorder.label === 'left half',
      occlusion: drawn > 0n && empty === 0n,
      timestamps: !timestamps || (begin > 0n && end >= begin),
    };
  `);
    expect(got).toEqual({
      ok: {
        error: null,
        left: "255,0,0,255",
        triangle: "0,255,0,255",
        clear: "0,0,255,255",
        label: true,
        occlusion: true,
        timestamps: true,
      },
    });
  },
  T,
);

requires(missing)(
  "animation frames slow down to the GPU's rate on a canvas the window does not show",
  async () => {
    const got = await inPage(`
    const d = await (await navigator.gpu.requestAdapter()).requestDevice();
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 64;
    canvas.style.cssText = 'position:absolute; top:5000px';
    document.body.appendChild(canvas);
    try {
      const context = canvas.getContext('webgpu');
      context.configure({ device: d, format: 'rgba8unorm' });
      const module = d.createShaderModule({ code: \`
        @group(0) @binding(0) var<uniform> rounds: vec4u;
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
          let xy = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3)); return vec4f(xy[i], 0, 1); }
        @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
          var x = p.x; for (var i = 0u; i < rounds.x; i++) { x = fract(sin(x * 12.9898 + p.y) * 43758.5453); }
          return vec4f(x); }\` });
      const pipeline = await d.createRenderPipelineAsync({ layout: 'auto', vertex: { module },
        fragment: { module, targets: [{ format: 'rgba8unorm' }] } });
      const uniform = d.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      const group = d.createBindGroup({ layout: pipeline.getBindGroupLayout(0),
        entries: [{ binding: 0, resource: { buffer: uniform } }] });
      const draw = () => {
        const encoder = d.createCommandEncoder();
        const pass = encoder.beginRenderPass({ colorAttachments: [
          { view: context.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }] });
        pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.draw(3); pass.end();
        d.queue.submit([encoder.finish()]);
        return d.queue.onSubmittedWorkDone();
      };
      for (let rounds = 64; ; rounds *= 2) {
        d.queue.writeBuffer(uniform, 0, new Uint32Array([rounds, 0, 0, 0]));
        const started = performance.now();
        await draw();
        if (performance.now() - started > 60) break;
      }
      let drawn = 0, finished = 0, ahead = 0;
      const until = performance.now() + 1500;
      await new Promise((resolve, reject) => {
        const frame = () => {
          if (performance.now() > until) return resolve();
          drawn++;
          ahead = Math.max(ahead, drawn - finished);
          draw().then(() => finished++, reject);
          requestAnimationFrame(frame);
        };
        requestAnimationFrame(frame);
      });
      return { drew: drawn > 3, bounded: ahead <= 5 || ahead };
    } finally { canvas.remove(); d.destroy(); }
  `);
    expect(got).toEqual({ ok: { drew: true, bounded: true } });
  },
  T,
);

if (process.platform === "win32" && process.env.SK_GPU_SHARED !== "0" && process.env.SK_GPU_PRESENT !== "readback") {
  requires(missing)(
    "a canvas drawn by a timer runs at the pace of any timer in a minimised window",
    async () => {
      const got = await inPage(`
      const d = await (await navigator.gpu.requestAdapter()).requestDevice();
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 32;
      document.body.appendChild(canvas);
      const context = canvas.getContext('webgpu');
      context.configure({ device: d, format: 'rgba8unorm' });
      const { appWindow } = __SK_WINDOW__;
      let timer;
      const draw = () => {
        const encoder = d.createCommandEncoder();
        encoder.beginRenderPass({ colorAttachments: [{ view: context.getCurrentTexture().createView(),
          loadOp: 'clear', storeOp: 'store' }] }).end();
        d.queue.submit([encoder.finish()]);
      };
      const steps = async (work) => {
        let count = 0;
        const step = () => { work(); count++; timer = setTimeout(step); };
        step();
        await new Promise(resolve => setTimeout(resolve, 1500));
        clearTimeout(timer);
        return count;
      };
      try {
        appWindow.minimize();
        await new Promise(resolve => setTimeout(resolve, 1000));
        const plain = await steps(() => {});
        return { plain, drawn: await steps(draw) };
      } finally { clearTimeout(timer); appWindow.restore(); canvas.remove(); d.destroy(); }
    `);
      const { plain, drawn } = (got as { ok: { plain: number; drawn: number } }).ok;
      expect(drawn).toBeGreaterThan(plain / 2);
      expect(drawn).toBeLessThan(plain * 1.5);
    },
    T,
  );

  requires(missing ?? (await webgpu({ features: ["float32-filterable"] })))(
    "a separate validation context shares the renderer's native D3D12 canvas path",
    async () => {
      interface Stats {
        webgpuPresentation: { atlasGpuCopies: number; readbackDisplayFrames: number; atlasCpuFallbacks: number };
      }
      const stats = async () => ((await app.send("mem", {})) as Stats).webgpuPresentation;
      const before = await stats();
      const result = await inPage(`
      const adapter = await navigator.gpu.requestAdapter();
      const d = await adapter.requestDevice({ requiredFeatures: ["float32-filterable"] });
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 32;
      canvas.style.cssText = "position:absolute; left:10px; top:10px; width:32px; height:32px";
      document.body.appendChild(canvas);
      try {
        const ctx = canvas.getContext("webgpu");
        ctx.configure({device:d, format:navigator.gpu.getPreferredCanvasFormat(), alphaMode:"opaque"});
        const enc = d.createCommandEncoder();
        const pass = enc.beginRenderPass({colorAttachments:[{view:ctx.getCurrentTexture().createView(),
          clearValue:[1,0,0,1], loadOp:"clear",storeOp:"store"}]});
        pass.end(); d.queue.submit([enc.finish()]);
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        return true;
      } finally { canvas.remove(); d.destroy(); }
    `);
      expect(result).toEqual({ ok: true });
      const after = await stats();
      expect(after.atlasGpuCopies).toBeGreaterThan(before.atlasGpuCopies);
      expect(after.readbackDisplayFrames).toBe(before.readbackDisplayFrames);
      expect(after.atlasCpuFallbacks).toBe(before.atlasCpuFallbacks);
    },
    T,
  );
}
