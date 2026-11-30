import { hid } from "skathi:hid";

export const device = hid.open({ vendorId: 0x1209, productId: 0x0001 });
