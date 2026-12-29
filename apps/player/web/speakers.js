// Plays the samples that the player's mixer leaves in a ring in its memory.

const SIDES = 2;
const HEADER = 2;

class Ring extends AudioWorkletProcessor {
  constructor({ processorOptions: { place, length, memory } }) {
    super();
    this.length = length;
    this.counts = new Uint32Array(memory.buffer, place, HEADER);
    this.samples = new Float32Array(memory.buffer, place + HEADER * 4, length * SIDES);
  }

  process(_, [sides]) {
    const [written, read] = [Atomics.load(this.counts, 0), Atomics.load(this.counts, 1)];
    const ready = Math.min((written - read) >>> 0, sides[0].length);
    for (let frame = 0; frame < ready; frame++) {
      const place = (((read + frame) >>> 0) % this.length) * SIDES;
      sides.forEach((side, number) => (side[frame] = this.samples[place + number]));
    }
    Atomics.store(this.counts, 1, (read + ready) >>> 0);
    return true;
  }
}

registerProcessor("ring", Ring);
