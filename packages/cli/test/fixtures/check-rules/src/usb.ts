import { usb } from "skathi:usb";

export const device = usb.open({ vendorId: 0x1209, productId: 0x0001 });
