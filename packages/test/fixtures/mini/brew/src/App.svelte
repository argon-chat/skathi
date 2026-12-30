<script lang="ts">
  import { pours } from "./recipe";
  import Volume from "./Volume.svelte";

  let dose = $state(18);
  let ratio = $state(16);
  const total = $derived(dose * ratio);
  const recipe = $derived(pours(dose, ratio));
  const ratios = [14, 15, 16, 17, 18];

  function reset() {
    dose = 18;
    ratio = 16;
  }
</script>

<main class="sheet">
  <header>
    <h1>Pour over</h1>
    <button class="reset" onclick={reset} disabled={dose === 18 && ratio === 16}>Reset</button>
  </header>
  <div class="summary">
    <Volume label="COFFEE" quantity={dose} />
    <Volume label="WATER" quantity={total} />
    <button class="step" disabled={dose <= 8} onclick={() => dose--}>−</button>
    <button class="step" disabled={dose >= 60} onclick={() => dose++}>+</button>
  </div>
  <div class="legend">
    <span class="caption">BREW RATIO</span>
    {#if ratio < 16}
      <span class="flavour">Rich</span>
    {:else if ratio === 16}
      <span class="flavour">Balanced</span>
    {:else}
      <span class="flavour">Light</span>
    {/if}
  </div>
  <div class="ratios">
    {#each ratios as r}
      <button class:chosen={r === ratio} onclick={() => (ratio = r)}>1:{r}</button>
    {/each}
  </div>
  <div class="legend">
    <span class="caption">POUR SCHEDULE</span>
    <span class="caption">SCALE</span>
  </div>
  <section class="schedule">
    {#each recipe as step}
      <div class="pour">
        <span class="time">{step.time}</span>
        <span class="label">{step.title}</span>
        <span class="delta">+{step.add} g</span>
        <span class="target">{step.target} g</span>
      </div>
    {/each}
  </section>
  <span class="hint">Let the coffee drain until about 3:00.</span>
</main>

<style>
  .sheet {
    display: flex;
    flex-direction: column;
    padding: 28px 30px;
    background-color: #f5f0e5;
    color: #332922;
    font-family: "Segoe UI";
    font-size: 15px;
    width: 100%;
    height: 100%;
    gap: 15px;
  }
  header,
  .summary,
  .legend,
  .ratios,
  .pour {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  h1 {
    font-family: Georgia;
    font-size: 35px;
    font-weight: 600;
    margin: 0;
  }
  button {
    display: flex;
    align-items: center;
    justify-content: center;
    font-family: "Segoe UI";
    font-size: 15px;
    background-color: #ebe2d2;
    border-radius: 9px;
    padding: 9px 16px;
    border: 1px solid #dbceba;
    font-weight: 600;
    color: #4a382c;
  }
  button:hover {
    background-color: #deccb5;
  }
  button:disabled {
    opacity: 0.45;
  }
  .reset {
    font-size: 14px;
    border-radius: 20px;
  }
  .summary {
    margin-top: 5px;
    padding: 22px 18px;
    background: linear-gradient(115deg, #452e27, #733922);
    border-radius: 16px;
    color: #fff3da;
  }
  .step {
    width: 43px;
    height: 43px;
    border-radius: 24px;
    background-color: #f4d6b7;
    border-color: #f4d6b7;
    font-size: 24px;
    padding: 0;
  }
  .step:hover {
    background-color: #ffedd7;
  }
  .legend {
    margin-top: 10px;
  }
  .caption {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 1.4px;
    color: #876552;
  }
  .flavour {
    color: #a04425;
    font-weight: 600;
  }
  .ratios button {
    flex: 1;
  }
  .ratios .chosen {
    background-color: #a34225;
    border-color: #a34225;
    color: #fff7ea;
  }
  .schedule {
    display: flex;
    flex-direction: column;
    border-top: 1px solid #dacdb9;
  }
  .pour {
    padding: 13px 0;
    border-bottom: 1px solid #dacdb9;
    gap: 16px;
  }
  .time {
    font-family: Consolas;
    color: #995a3d;
    font-size: 14px;
  }
  .label {
    flex: 1;
    font-weight: 600;
  }
  .delta {
    color: #82664b;
    font-size: 14px;
  }
  .target {
    width: 62px;
    font-size: 17px;
    text-align: right;
    font-weight: 600;
  }
  .hint {
    margin-top: auto;
    color: #795b47;
    font-size: 14px;
  }
</style>
