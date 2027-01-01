registerProcessor(
  "reply",
  class extends AudioWorkletProcessor {
    constructor(options: AudioWorkletNodeOptions) {
      super();
      this.port.onmessage = (event) => this.port.postMessage(String(options.processorOptions) + String(event.data));
    }

    process() {
      return true;
    }
  },
);
