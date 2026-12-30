<script lang="ts">
  let { label, quantity }: { label: string; quantity: number } = $props();
</script>

<section class="figure">
  <span class="caption">{label}</span>
  <span class="number">{quantity} g</span>
</section>

<style>
  .figure {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .caption {
    color: #e9b898;
  }
  .number {
    font-size: 35px;
    font-weight: 600;
  }
</style>
