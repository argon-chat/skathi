class Echo extends AudioWorkletProcessor {
  constructor() {
    super();
    this.port.onmessage = (event) => this.port.postMessage("reply:" + String(event.data));
  }

  process() {
    return true;
  }
}

registerProcessor("echo", Echo);
