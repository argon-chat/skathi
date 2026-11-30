import { serial } from "skathi:serial";

export const port = serial.open("COM3", { baudRate: 115200 });
