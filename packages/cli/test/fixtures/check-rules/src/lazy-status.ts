export const online = async () => {
  const { network } = await import("skathi:network");
  return network.online;
};
