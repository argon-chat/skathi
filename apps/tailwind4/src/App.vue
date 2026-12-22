<template>
  <main class="group flex flex-col gap-4 bg-white p-4 text-slate-900 sm:p-6 dark:bg-slate-900 dark:text-white">
    <div
      class="h-1 w-full origin-left bg-brand animate-[trail-progress_linear_both] [animation-timeline:scroll(root)] [animation-range:0_50%]"
    ></div>
    <h1 class="text-3xl font-bold group-hover:opacity-80 group-focus:opacity-90">Trail conditions</h1>
    <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
      <div class="peer bg-brand p-4 text-white">Ridge trail · Open</div>
      <div class="bg-slate-200 p-4 text-slate-900 peer-hover:opacity-70 peer-focus:opacity-60">
        Creek trail · Closed
      </div>
    </div>
    <div class="flex w-fit divide-x divide-y border-x-2 rounded-s-lg place-content-center">
      <span class="size-10 place-self-center rounded-full bg-brand scale-90">A</span>
      <span class="box-content rounded-ss-lg scale-x-75 indent-2 text-balance">Ridge trail conditions</span>
    </div>
    <div class="flex gap-4 divide-x divide-dotted">
      <span class="border-2 border-dotted overline decoration-dashed">Trailhead</span>
      <span class="border-4 border-double underline decoration-double">Ridge</span>
      <span class="underline decoration-dotted text-justify">Follow the path to the lake</span>
    </div>
    <div class="divide-x-reverse divide-y-reverse divide-x divide-y divide-double">
      <span class="rounded-e-full">North</span><span class="text-clip -underline-offset-2">South</span>
    </div>
    <input required class="text-3xl caret-red-500 required:opacity-90 not-focus:p-2" value="Ridge trail" />
    <input
      required
      type="number"
      min="1"
      max="9"
      placeholder="Hikers"
      class="valid:opacity-90 invalid:opacity-80 user-valid:opacity-70 user-invalid:opacity-60 in-range:opacity-50 out-of-range:opacity-40 placeholder-shown:opacity-30"
    />
    <div class="flex gap-4 text-indigo-500">
      <span class="ring-2 inset-ring-2">Lookout</span>
      <span class="bg-linear-to-r from-indigo-500 to-pink-500 mask-t-from-50% mask-x-from-75%">Elevation</span>
      <span class="bg-brand mask-radial-from-50% mask-conic-from-75%">Compass</span>
    </div>
    <div
      class="overflow-auto scrollbar-gutter-both transform-content bg-clip-content bg-brand border-red-500 outline-blue-500 outline-2 -outline-offset-2"
    >
      <span class="border-inherit bg-inherit outline-inherit box-decoration-clone [zoom:125%]">Contour lines</span>
    </div>
    <div
      class="trail complete h-2 w-(--trail-length) bg-brand transition-[--trail-length] duration-300 ease-linear"
    ></div>
    <details class="open:opacity-80">
      <summary>Route notes</summary>
      Follow the ridge markers.
    </details>
  </main>
</template>
