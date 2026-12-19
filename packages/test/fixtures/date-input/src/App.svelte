<script lang="ts">
  let time = $state("");
</script>

<input id="time" type="time" lang="en-GB" bind:value={time} />
<p id="echo">{time}</p>
<button id="reset" onclick={() => (time = "21:45")}>Reset</button>
