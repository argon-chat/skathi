Promise.resolve = () => 1;
Object.defineProperty(Promise.prototype, "then", { value: () => 2 });
Array.prototype.then = (resolve) => resolve(3);
Map.prototype.then ??= () => 4;
Reflect.set(Uint8Array.prototype, "then", () => 5);
Array.prototype.last = function () { return this[this.length - 1]; };
Number.prototype.then = () => 6;
delete Array.prototype.then;
Reflect.deleteProperty(Array.prototype, "then");
Reflect.deleteProperty(Object.prototype, "absent");
Reflect.deleteProperty(Promise.prototype, "then");

function local(Promise, Array) {
  Promise.resolve = () => 7;
  Array.prototype.then = () => 8;
}
local({}, class {});
