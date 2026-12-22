const ran: string[] = [];

export function show(): void {
  const element = document.querySelector("#log");
  if (element) element.textContent = ran.join(" ");
}

/** Notes that a module ran. */
export function note(name: string): void {
  ran.push(name);
  show();
}
