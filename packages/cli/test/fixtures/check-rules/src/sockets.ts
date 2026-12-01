import { TcpSocket } from "skathi:network";

export const plc = TcpSocket.connect({ host: "192.168.1.50", port: 502 });
export const other = TcpSocket.connect({ host: "192.168.1.60", port: 502 });
export const broker = TcpSocket.connect({ host: "Broker.Plant.Local", port: 1883 });
export const apex = TcpSocket.connect({ host: "plant.local", port: 1883 });
export const web = TcpSocket.connect({ host: "example.com", port: 443 });
