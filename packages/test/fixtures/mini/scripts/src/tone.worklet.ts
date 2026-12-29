class Tone extends AudioWorkletProcessor {
  private sent = false;

  process(_inputs: Float32Array[][], outputs: Float32Array[][]) {
    const channel = outputs[0]![0]!;
    channel.fill(0.25);
    if (!this.sent && currentFrame >= 128 && currentTime > 0 && channel[0] === 0.25) {
      this.sent = true;
      this.port.postMessage(channel.length);
    }
    return true;
  }
}

registerProcessor("tone", Tone);
