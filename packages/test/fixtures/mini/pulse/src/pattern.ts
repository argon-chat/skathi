export class Pattern {
  levels = [2, 1, 1, 1, 2, 1, 1, 1];

  cycle(position: number) {
    this.levels[position] = (this.levels[position]! + 1) % 3;
  }

  clear() {
    this.levels = this.levels.map(() => 0);
  }

  fill() {
    this.levels = this.levels.map((_, i) => (i % 4 === 0 ? 2 : 1));
  }

  sounding() {
    return this.levels.filter((level) => level > 0).length;
  }

  accents() {
    return this.levels.reduce((n, hit) => n + (hit === 2 ? 1 : 0), 0);
  }
}
