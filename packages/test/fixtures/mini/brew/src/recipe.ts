export function pours(grams: number, ratio: number) {
  const bloom = grams * 3;
  const water = grams * ratio;
  const second = Math.round((water - bloom) / 2);
  return [
    { time: "0:00", title: "Bloom", add: bloom, target: bloom },
    { time: "0:40", title: "First pour", add: second, target: bloom + second },
    { time: "1:25", title: "Final pour", add: water - bloom - second, target: water },
  ];
}
