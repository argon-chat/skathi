interface Order {
  item: string;
  quantity: number;
  price?: number;
}

const orders: Order[] = [
  { item: "Pears", quantity: 12, price: 3 },
  { item: "Apples", quantity: 3, price: 2.5 },
  { item: "Figs", quantity: 20 },
];

export function report(): void {
  console.group("Orders");
  console.table(orders);
  console.groupCollapsed("Checks");
  console.count("check");
  console.assert(
    orders.every((o) => o.price !== undefined),
    "%d orders have no price",
    1,
  );
  console.groupEnd();
  console.trace("sent");
  console.groupEnd();
}

export function total(order: Order): number {
  if (order.price === undefined) throw new Error(`No price for ${order.item}`);
  return order.quantity * order.price;
}

export function sum(): number {
  return orders.reduce((all, order) => all + total(order), 0);
}
