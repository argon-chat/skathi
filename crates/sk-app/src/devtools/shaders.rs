use super::*;
use sk_runtime::redjs::api::{Context, Value};

const REGISTRY: &str = r#"
(() => {
  const sets = new Map(), bindings = new Map();
  let next = 1;
  function collect() {
    for (const [id,b] of bindings) if (!b.group.deref()) bindings.delete(id);
    for (const [id,s] of sets) if (!s.loaded.deref() && !Array.from(bindings.values()).some(b=>b.set===id)) sets.delete(id);
  }
  function loaded(device, spec, shader) {
    collect();
    const id = next++, bind = shader.bindGroup;
    const structs = Object.entries(spec.structs || {}).map(([name,s])=>({name,hints:s.hints}));
    sets.set(id,{key:spec.key,structs,loaded:new WeakRef(shader)});
    Object.defineProperty(shader,"bindGroup",{configurable:true,value:function(name,resources,...args) {
      const group = bind.call(this,name,resources,...args);
      if (bindings.size >= 256) collect();
      for (const [slot,type] of Object.entries(spec.bufferStructs?.[name] || {})) {
        const writer = resources[slot];
        const editable = writer?.struct && typeof writer.upload === "function" && typeof writer.set === "function";
        bindings.set(next++,{set:id,name,slot,type,group:new WeakRef(group),device:new WeakRef(device),
          writer:editable ? new WeakRef(writer) : null});
      }
      return group;
    }});
  }
  function read(writer,member) {
    const t = member.type.wgsl || "";
    const type = t.includes("u32") ? Uint32Array : t.includes("i32") ? Int32Array : t.includes("f16") ? Float16Array : Float32Array;
    const n = Number(/^vec([234])/.exec(t)?.[1] || 1);
    return Array.from(new type(writer.buffer,writer.byteOffset+member.offset,n));
  }
  function query({op="list",binding,field,value}) {
    collect();
    if (op !== "list") {
      const b=bindings.get(binding), w=b?.writer?.deref(), device=b?.device.deref();
      if (!w || !device) throw Error("Binding expired. Refresh shaders.");
      const hint=w.struct.hints[field], member=w.struct.members.find(m=>m.name===field);
      if (!hint || !member || !["set","reset"].includes(op)) throw Error("Choose a hinted field and set or reset.");
      const n=read(w,member).length;
      const values=op==="reset" ? hint.default || Array(n).fill(0) : JSON.parse(value);
      const a=Array.isArray(values)?values:[values];
      if (a.length!==n || !a.every(Number.isFinite)) throw Error("Enter "+n+" numeric components.");
      if (op==="set" && hint.range && a.some(x=>x<hint.range[0]||x>hint.range[1])) throw Error("Use the displayed range.");
      w.set(field,n===1?a[0]:a).upload(device);
    }
    return Array.from(sets,([id,s])=>({id,key:s.key,structs:s.structs,bindings:Array.from(bindings)
      .filter(([,b])=>b.set===id).map(([binding,b])=>{
        const w=b.writer?.deref();
        return {binding,group:b.name,slot:b.slot,type:b.type,editable:!!w,fields:w?
          w.struct.members.filter(m=>w.struct.hints[m.name]).map(m=>({name:m.name,...w.struct.hints[m.name],value:read(w,m)})):[]};
      })}));
  }
  return {loaded,query};
})()
"#;

#[cfg(feature = "webgpu")]
pub(crate) unsafe fn loaded(g: *mut std::ffi::c_void, device: u64, spec: u64, shader: u64) {
    // SAFETY: loadShader owns the current context and the arguments are live for this call.
    let c = unsafe { Context::from_raw(g) };
    let shader = Value(shader);
    c.protect(shader);
    let result = (|| {
        let key = "__sk_shader_inspector";
        let registry = match c.global_get(key) {
            Ok(v) if v != Value::undefined() => v,
            _ => {
                let v = c.eval_named(REGISTRY, "sk://devtools-shaders.js")?;
                c.global_set(key, v)?;
                v
            }
        };
        let f = c.get(registry, &c.atom("loaded"))?;
        c.call(f, registry, &[Value(device), Value(spec), shader])
    })();
    c.unprotect(shader);
    if result.is_err() {
        sk_tree::log::record("warn", "Shader inspection unavailable. Reload the shader.")
    }
}
pub(super) fn command(args: request::Shaders) -> Result<serde_json::Value, String> {
    let js = format!(
        "globalThis.__sk_shader_inspector?.query({}) ?? []",
        proto::to_wire(&args)
    );
    let text = JsRuntime::with(|rt| eval::evaluate(rt.ctx(), &js))?;
    let result: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if let Some(message) = result["exception"].as_str() {
        return Err(message.into());
    }
    Ok(result["value"].clone())
}
