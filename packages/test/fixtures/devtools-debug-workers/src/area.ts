export function area(width: number, height: number): number {
  const size = { width, height };
  const result = size.width * size.height;
  return result;
}
