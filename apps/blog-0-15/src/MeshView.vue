<template>
  <main class="page">
    <div class="mesh">
      <span class="place">Tromsø</span>
      <span class="line">Aurora tonight, clear until four</span>
    </div>
  </main>
</template>

<style scoped>
.page {
  height: 100%;
  box-sizing: border-box;
  padding: 20px;
}
/* There and back is 8 s, the length of the clip. */
@keyframes drift {
  from {
    background-image: mesh-gradient(
      3 3 in oklab,
      #1e1b4b 0% 0%,
      #1e3a8a 40% 0%,
      #0c4a6e 100% 0%,
      #0f766e 0% 38%,
      #34d399 24% 28%,
      #7c3aed 100% 66%,
      #312e81 0% 100%,
      #be185d 64% 100%,
      #1e1b4b 100% 100%
    );
  }
  to {
    background-image: mesh-gradient(
      3 3 in oklab,
      #1e1b4b 0% 0%,
      #0f766e 62% 0%,
      #0c4a6e 100% 0%,
      #1e3a8a 0% 68%,
      #22d3ee 76% 62%,
      #e879f9 100% 32%,
      #312e81 0% 100%,
      #7c3aed 34% 100%,
      #1e1b4b 100% 100%
    );
  }
}
.mesh {
  height: 100%;
  box-sizing: border-box;
  padding: 36px 40px;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 6px;
  border-radius: 26px;
  animation: drift 4s ease-in-out infinite alternate;
}
.place {
  font-size: 56px;
  font-weight: 700;
  color: #ffffff;
}
.line {
  font-size: 18px;
  color: #ffffffcc;
}
</style>
