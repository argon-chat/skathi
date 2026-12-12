import { init } from "guarded";
import DEV from "guard-env";
import { Simd, type F32Expr } from "skathi:intrinsics";

init();

const unused = (x: F32Expr) => x.mul(1e40);
const shared = (x: F32Expr) => x.add(1e40);
if (DEV) {
  Simd.kernelF32(unused);
  Simd.kernelF32(shared);
  Simd.kernelI32((x) => x).run();
}
console.log(unused, Simd.kernelF32(shared));
if (__DEV__) {
  Simd.kernelF32((x) => x.mul(1e40));
}
Simd.kernelF64((x) => x).run();
