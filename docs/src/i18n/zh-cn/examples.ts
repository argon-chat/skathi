import type en from "../en/examples";

export default {
  gallery: {
    title: "六款应用模板，**每个像素都由 Skathi 绘制**",
    label: "应用模板",
    player: {
      name: "音乐播放器",
      summary: "Svelte 5 · 用着色器绘制频谱、极光和玻璃效果",
      description: "播放器模板中，专辑封面周围的环形频谱随曲目变色，点击喜欢时会飘出爱心。",
    },
    draw: {
      name: "绘图",
      summary: "Vue · 支持多种画笔、颜料和图层，每一笔都能回放",
      description: "绘图模板回放画师的创作过程。戴着猫耳耳机的紫发女孩逐渐成形，工具栏也随画师的操作切换工具和颜色。",
    },
    weather: {
      name: "天气",
      summary: "Vue 3 · 用着色器绘制天空、雨、闪电和霜",
      description: "天气模板中，手绘山谷先是下雨，接着电闪雷鸣，最后飘起了雪。玻璃面板上先挂满水珠，随后结了霜。",
    },
    sequencer: {
      name: "鼓机",
      summary: "Svelte 5 · 用着色器绘制旋钮、按键和电平表",
      description:
        "鼓机模板播放一段节奏，按键随鼓点亮起，颜色对应各自的音轨。转动旋钮调节过载和回声，下一个小节切换到另一段节奏。",
    },
    rv32: {
      name: "RISC-V 工作台",
      summary: "Vue · 用模拟器运行 Doom 引擎，内置调试器",
      description:
        "rv32 模板中的 RISC-V 模拟器正在运行第一人称射击游戏，旁边显示寄存器和待执行的指令。暂停后可逐条执行指令或逐帧运行。",
    },
    fluidsim: {
      name: "流体模拟",
      summary: "Vue · 在 GPU 上模拟水、黏液和熔岩",
      description: "流体模拟模板中，海水流过沙滩上的黑色礁石，在四周泛起泡沫。用画笔拨动水面，水花随之溅起。",
    },
  },
  madeWith: {
    title: "用 Skathi 开发，**现已上线**",
    source: "源码",
    github: "在 GitHub 上查看 {app} 的源码",
    invite: "你也用 Skathi 做了应用？欢迎在这里展示。",
    submit: "提交应用",
    apps: {
      "Argon Chat": {
        text: "和队友发消息、语音聊天、看直播，还能在通话里一起玩游戏。",
        alt: "Argon Chat 左侧是文字和语音频道，中间是聊天记录，右侧列出成员和他们正在玩的游戏。",
      },
      "Frame Player 2": {
        text: "基于 libmpv 的免费开源视频播放器。透过毛玻璃控制栏，还能看到背后模糊的电影画面。",
        alt: "Frame Player 2 正在播放一部关于夜空的影片。黑洞占满窗口，画面上悬浮着毛玻璃控制栏，时间轴上方显示章节预览。",
      },
    },
  },
  demo: {
    title: "写好组件，**打开原生窗口**",
    intro:
      "继续用你熟悉的 Vue 写法，搭配 `ref`、模板、局部样式和 Pinia 状态管理。也可以选用 Svelte 5 模板，用符文（runes）编写组件。",
    render:
      "Skathi 直接用原生渲染器绘制框架生成的组件树，应用无需打包 DOM，也无需启动浏览器。保存文件，当前窗口就会更新。",
    guide: "了解运行时的工作原理",
    label: "组件的 Vue 和 Svelte 实现",
    window: "组件打开的原生窗口",
    greeting: "你好，原生窗口！",
    hint: "点击按钮，看看哪些代码行会高亮。",
  },
  counter: {
    other: "已点击 {count} 次",
  },
  editor: {
    label: "富文本与代码",
    title: "聊天输入框和代码编辑器，**共用一个元素**",
    intro:
      "`<sk-editor>` 是原生编辑元素，不依赖 `contenteditable` 属性。它负责管理文本、光标、输入法和撤销历史，支持 `v-model` 双向绑定。提及用户的标签和自定义表情都是组件里的真实元素，编辑时各自作为一个整体。",
    styles:
      "加粗、链接等标记跟随文字移动。语法高亮、搜索结果和拼写错误波浪线属于装饰，不会写入文本值。用 CSS 的 `::mark()`、`::line()`、`::decoration()`、`::gutter` 和 `::line-number` 就能设置样式。",
    guide: "`<sk-editor>` 元素",
    chatVideo:
      "在聊天框里输入文字，插入提及 Mira 的标签。拼错的单词下方出现波浪线。将两个词加粗并改成粉色，再逐步撤销，直到输入框清空。",
    chatCaption:
      "在聊天框里，提及用户的标签是一个独立元素。拼写错误会标上波浪线，还能给文字加粗、上色，再一步步撤销到空白状态。",
    codeVideo:
      "代码编辑器左侧显示行号、绿色和蓝色的差异标记以及断点。横向滚动长行时，左侧栏固定不动。搜索会高亮所有匹配项。画面快速滚过数千行，跳到第 10 万行再返回。",
    codeCaption:
      "同一个元素设置了 `white-space: pre` 后就能用来编辑代码。左侧栏显示差异标记，搜索结果以圆角底色高亮，还能直接跳到第 10 万行。",
    performance: "再长的文件，也只排版可见行",
    performanceDetail:
      "编辑器先估算屏幕外每一行的高度，等它滚入视野时再排版。在同一台机器上用调试版打开 6,000 行的文件，首帧耗时从 213 毫秒降至 5.9 毫秒。",
    allLines: {
      name: "全文",
      how: "对每一行排版",
    },
    visibleLines: {
      name: "可见行",
      how: "仅对可见行排版",
    },
    firstFrame: "打开 10 万行文件的首帧耗时",
    slowestScroll: "单次滚动的最长耗时",
  },
} satisfies typeof en;
