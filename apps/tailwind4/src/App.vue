<template>
  <main class="group flex flex-col gap-4 bg-white p-4 text-slate-900 sm:p-6 dark:bg-slate-900 dark:text-white">
    <h1 class="text-3xl font-bold group-hover:opacity-80 group-focus:opacity-90">Trail conditions</h1>
    <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
      <div class="peer bg-brand p-4 text-white">Ridge trail · Open</div>
      <div class="bg-slate-200 p-4 text-slate-900 peer-hover:opacity-70 peer-focus:opacity-60">
        Creek trail · Closed
      </div>
    </div>
    <input required class="text-3xl required:opacity-90 not-focus:p-2" value="Ridge trail" />
    <details class="open:opacity-80">
      <summary>Route notes</summary>
      Follow the ridge markers.
    </details>
  </main>
</template>
