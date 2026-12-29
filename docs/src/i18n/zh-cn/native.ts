import type en from "../en/native";

export default {
  isolates: {
    label: "脚本隔离",
    title: "运行第三方代码，**让它与应用隔离**",
    overview:
      "无论是第三方插件、用户编写的宏，还是模型刚生成的代码，都可以放在独立的 JavaScript 环境中运行。每个隔离环境都有自己的全局对象，默认无法使用 `fetch`，也不能访问文件或应用中的对象。",
    limits:
      "你可以只授予脚本需要的权限，限制内存用量和执行时间，甚至能中断正在执行的循环。只需一个选项就能决定脚本与应用之间的隔离级别。",
    guide: "脚本隔离指南",
    levelsLabel: "三种隔离级别",
    levels: {
      low: {
        title: "Low · 独立的 Realm",
        text: "共用应用的虚拟机，最多可同时运行 256 个小脚本。",
      },
      moderate: {
        title: "Moderate · 独立虚拟机",
        text: "独享堆和线程，脚本卡住也不会阻塞界面渲染。",
      },
      max: {
        title: "Max · 独立进程",
        text: "脚本崩溃或内存耗尽只会影响辅助进程。",
      },
    },
    codeComment: "扩展只能导入 host:notes 并访问一个 API。",
    grantsTitle: "按需授予权限",
    grantsIntro: "`create()` 的每个选项都控制一项权限。省略某个选项，对应的全局对象就不存在，或相应的模块无法导入。",
    grants: {
      expose: "以 host: 模块的形式导入你提供的函数",
      modules: "按名称开放标准库模块和原生模块",
      fs: "设置单个文件或整个目录树的读写权限",
      net: "按 URL 模式限制 fetch、WebSocket 和 TCP",
      storage: "独立的 localStorage、sessionStorage 和 IndexedDB",
      partition: "隔离环境销毁后仍可保留的 Cookie、存储和缓存，与应用相互独立",
      limits: "限制内存用量和单个任务的执行时间",
    },
  },
  surface: {
    title: "将原生渲染的画面**合成到界面中**",
    overview:
      "用 `<sk-surface>` 就能显示原生代码绘制的画面，比如基于 libmpv 的视频播放器、游戏引擎的视口，或另一个进程的渲染输出。和普通元素一样，它支持 `object-fit`、`border-radius`、裁剪、变换、透明度和层叠顺序。Vue 或 Svelte 控件可以直接叠在画面上，无需额外的窗口。",
    present:
      "渲染线程按名称向对应的元素提交帧。提交操作保存帧后立即返回，无需等待界面更新。不可见的帧也不会上传到 GPU。",
    guide: "接入原生渲染帧",
    codeComment: "画面不可见时跳过渲染",
    player: {
      title: "播放器",
      description: "原生渲染器绘制的圆角画面，上面叠加了应用的播放控件",
      caption: "画面来自你的渲染器，上面叠加的是用 Vue 编写的控件。圆角由 `border-radius` 设置。",
    },
    timeline: {
      title: "逐帧跟踪显示状态和丢帧原因",
      events:
        "每帧只触发一次事件，事件按顺序送达。`Presented` 记录这一帧首次显示时的屏幕刷新，`Dropped` 则给出丢帧原因，包括 `Superseded`、`Hidden`、`DeviceLost` 或 `Closed`。播放器可以据此同步播放时钟和屏幕刷新，mpv 的 display-sync 也能获知每次实际翻帧的时间。",
      refreshes: "{count} 次刷新",
      example:
        "在 Skathi 的示例中，165 Hz 屏幕以 24 fps 播放视频。每帧都会触发 `Presented`，连续八帧分别显示 7、7、7、7、7、7、7 和 6 个刷新周期。",
    },
    display: {
      headroom: "屏幕当前能显示的最高亮度，1.0 代表 SDR 白色",
      potentialHeadroom: "屏幕能达到的亮度上限，Mac 上按亮度调至最高时计算",
      sdrWhiteNits: "用户在 Windows HDR 模式下设置的 SDR 白色亮度",
      hdr: "Windows 是否已开启 HDR，或 Mac 屏幕是否有 EDR 亮度余量",
      refreshRate: "屏幕刷新率，单位为 Hz",
      variableRefresh: "macOS 上的 ProMotion 或 Adaptive-Sync",
    },
    displayNote:
      "渲染端通过 `surface.info()` 能读取相同的信息，还能获取上一次垂直消隐时间和刷新周期。CSS 的 [`dynamic-range-limit`](/css/dynamic-range-limit/) 也会影响渲染端，`content_headroom()` 给出画面的目标峰值亮度。",
    sources: {
      title: "从不同渲染器接收画面",
      description: "在 Windows 和 macOS 上，Skathi 直接在 GPU 上复制画面，随后交还纹理，无需把数据传回 CPU。",
      direct3d12: "使用围栏同步的 Direct3D 12",
      sharedHandles: "其他设备或进程提供的共享句柄",
      vulkan: "通过共享纹理接入 Vulkan",
      pixelBuffers: "来自 VideoToolbox、AVFoundation 或 ScreenCaptureKit 的 CVPixelBuffer",
      everywhere: "各平台",
      cpuBgra: "CPU 提供的 BGRA 和 BGRX 帧",
      cpuHalfFloats: "CPU 提供的半精度浮点帧",
      linux: "Linux 支持 CPU 帧",
    },
    hdr: {
      title: "用 HDR 显示半精度浮点帧",
      rangeLabel: "所有屏幕都能显示 0 到 1.0 的亮度值。HDR 屏幕还能显示高于 1.0 的部分，最高可达屏幕的亮度上限。",
      sdrRange: "0 到 1.0 在所有屏幕上都能显示",
      hdrRange: "高于 1.0 的部分在 HDR 屏幕上可显示到屏幕的亮度上限",
      format:
        "把输出格式设为 `Rgba16Float`，就可以接收 CPU 或 GPU 提供的线性扩展 sRGB 半精度浮点帧（FP16）。SDR 内容与 8 位模式下的显示效果相同。在 SDR 屏幕上，超过 SDR 白色亮度的高光会被截断。",
      output:
        "在 HDR 屏幕上，只要这类画面可见，窗口就会切换到 HDR 输出。高光可以达到屏幕的亮度上限，也可以用 `dynamic-range-limit` 为每个元素单独设限。窗口其余部分保持 SDR 白色亮度。播放器根据 `content_headroom()` 调整输出，就能适配两种屏幕的峰值亮度。",
      platforms: "Windows 和 macOS 支持 GPU 帧和 HDR 输出。Linux 使用 CPU 帧，窗口保持 SDR 输出。",
    },
  },
  layer: {
    label: "原生图层",
    title: "在页面下方**使用自己的交换链**",
    overview:
      "`<sk-surface>` 把渲染好的帧合成到页面中。如果应用需要自行呈现画面，例如有独立交换链和 HDR 输出的播放器、游戏视图或地图，可以用 `<sk-layer>` 在页面下方的对应位置显示原生图层。元素本身不绘制内容。CSS 负责定位，祖先元素负责裁剪，`border-radius` 设置圆角，页面的半透明控件则叠在画面上方。",
    placement:
      "Skathi 在绘制元素时把位置信息传给原生图层，让两者在同一帧内同步移动。窗口重建合成器或视图移到另一个窗口时，Skathi 会重新挂载图层。",
    guide: "在页面下方嵌入原生图层",
    diagram: {
      description:
        "三个图层先分开再合成一帧。底层是原生画面，中间的页面在 sk-layer 所在位置留出圆角开口，顶层是页面标题和控件。",
      chip: "原生图层",
      title: "由你的渲染器绘制",
      uiLabel: "页面 UI",
      ui: "文字和控件叠加在画面上方",
      page: "由 CSS 控制位置、裁剪和圆角",
      nativeLabel: "你的图层",
      native: "交换链、游戏视图或地图",
    },
    video: {
      description:
        "原生代码绘制的动态等离子体图案铺满圆角卡片，标签和标题浮在上方。卡片缩成圆形，画面随之裁剪。元素设为 display: none 后画面消失，随后宽卡片重新出现。",
      caption:
        "画面由宿主程序绘制，标签、标题和按钮由页面绘制。元素缩成圆形时，图层随之变圆，设为 `display: none` 时，图层也会隐藏。",
    },
    comments: {
      player: "你的可视对象、交换链或视图",
      attach: "将图层移到这个窗口。",
      show: "在 at.bounds 内显示，按 at.clip 裁剪",
      hide: "隐藏",
    },
    attach: "首次绘制、切换窗口或重建合成器时，指定图层要附加到的窗口",
    place: "在呈现画面前设置边界、裁剪区域、圆角半径、缩放比例和不透明度。传入 `None` 即可隐藏图层。",
  },
} satisfies typeof en;
