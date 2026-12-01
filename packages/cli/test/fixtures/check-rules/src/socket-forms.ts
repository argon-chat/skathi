import { TcpSocket } from "skathi:network";

const host = "192.168.1.70";
const port = 502;
export const short = TcpSocket.connect({ host, port });
const named = "192.168.1.71";
export const explicit = TcpSocket.connect({ host: named, port: 502 });
const base = { host: "192.168.1.72", port: 502 };
export const spread = TcpSocket.connect({ ...base, host: "192.168.1.73" });
const key: string = "host";
export const computed = TcpSocket.connect({ host: "192.168.1.74", port: 502, [key]: "192.168.1.75" });
