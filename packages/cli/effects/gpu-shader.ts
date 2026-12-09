// window.gpu shaders: the compiler in gpu/, by what the CLI, the bundlers and the tests use of it.

export {
  appSlangFiles,
  checkAppShaders,
  type SetFiles,
  SHADERS_DIR,
  type ShaderImports,
  shaderImports,
  shaderKey,
  type ShaderOptions,
  slangImport,
  writeShaderSet,
  writeShaderTypes,
} from "./gpu/app";
export { type Backend, BACKENDS, type BlobBackends, platformBackends, shaderBackends } from "./gpu/backends";
export { buildsBlobs, interfaceDisagreement, takesShaderModel, unsignedDxil } from "./gpu/blobs";
export { compileGpuShader } from "./gpu/compile";
export { shaderModule } from "./gpu/descriptor";
export { GPU_FEATURES } from "./gpu/features";
export { GPU_MODULES, GPU_PRELUDE, shaderModules } from "./gpu/library";
export { type NagaCheck, nagaCheck, type NagaResult } from "./gpu/naga";
export { classify } from "./gpu/scan";
export * from "./gpu/types";
export { vertexBufferLayout } from "./gpu/vertex";
