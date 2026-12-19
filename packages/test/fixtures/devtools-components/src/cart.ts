import { defineStore } from "pinia";

export const useCart = defineStore("cart", {
  state: () => ({ items: 2, price: 5 }),
  getters: {
    total: (s) => s.items * s.price,
  },
});
