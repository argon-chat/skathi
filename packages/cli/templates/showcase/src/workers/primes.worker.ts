import { countPrimes, type PrimesResult } from "./primes";

declare const self: DedicatedWorkerGlobalScope<number, PrimesResult>;

self.onmessage = (event) => self.postMessage(countPrimes(event.data));
