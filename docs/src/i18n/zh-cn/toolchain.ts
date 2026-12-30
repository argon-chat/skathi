import type en from "../en/toolchain";

export default {
  shading: {
    label: "着色效果",
    title: "直接用 CSS **调用着色器**",
    intro:
      "在 `shaders/` 目录中，每个 Slang 文件定义一种效果。Skathi 会为 Direct3D、Vulkan 和 Metal 分别编译着色器。你可以通过 CSS 自定义属性 `--shading` 调用它并传入参数。为这个属性设置过渡，就能平滑地改变参数，或在两种效果之间切换。",
    features: [
      "可应用于元素本身、元素背景或整个窗口",
      "可传入指针位置、时间、颜色、长度和纹理",
      "支持多遍渲染和反馈效果",
      "开发者工具的 Effects 面板可逐项调整参数",
    ],
    showcase: "showcase 模板中的效果",
    lens: {
      alt: "液态玻璃透镜折射出变形的英文单词 refraction 和两个彩色圆盘",
      caption: "`lens` 读取元素背后的画面，模拟液态玻璃的折射效果",
    },
    nebula: {
      alt: "蓝紫色星云缓缓流动，星光闪烁",
      caption: "`nebula` 每帧重绘经过域扭曲的噪声，让星云流动起来",
    },
  },
  aot: {
    label: "提前编译（AOT）",
    title: "将 TypeScript **编译成机器码**",
    intro:
      "发布应用时，可以跳过 JavaScript 引擎的预热阶段。`sk publish --aot` 先通过 Bun 的编译器前端将生产包转换为中间表示，再编译为机器码，将生成的原生映像嵌入应用。宿主启动时直接运行这份映像，省去了解析和解释执行脚本的步骤。",
    check: "运行 `sk check` 可以查看项目及其依赖的类型覆盖率，找出在 AOT 模式下可能报错或变慢的代码。",
    support:
      "[Mini AOT](/guides/aot/) 可以运行原生映像，无需随应用分发 JavaScriptCore。请在 Windows x64、Linux x64 或搭载 Apple 芯片的 Mac 上构建。Linux 和 macOS 目前需要本地工具链。",
    pipeline: {
      label: "AOT 构建流程",
      components: "组件和 TypeScript",
      bundle: {
        title: "生产构建产物",
        detail: "已移除未使用的代码并压缩",
      },
      ir: {
        title: "中间表示",
        detail: "由 Bun 的 AOT 前端生成",
      },
      machineCode: {
        title: "机器码",
        detail: "嵌入应用的原生映像",
      },
    },
  },
  simd: {
    title: "在 JavaScript 中使用 SIMD",
    intro:
      "`skathi:intrinsics` 把整个类型化数组交给原生循环处理。一个 SIMD 内核可以合并多步运算，只需遍历一次数组。AOT 构建可以把你写的公式编译成 Windows x64 和 Linux x64 上的 AVX2 循环或 macOS arm64 上的 NEON 循环。",
    formula: "`√(x² + y²)`（超过 100 万对数据）",
    loop: {
      name: "JavaScript 循环",
      how: "每次处理一对数据",
    },
    calls: {
      name: "调用 4 次 Simd",
      how: "遍历 4 次，2 个临时数组",
    },
    kernel: {
      name: "单个内核",
      how: "遍历 1 次，每步 8 个浮点数",
    },
    guide: "SIMD 指南",
    comments: {
      length: "写一次公式，执行时只需一次原生循环。",
      distance: "直接返回一个数，无需中间数组。",
    },
  },
  embed: {
    title: "在 Rust 中嵌入界面，**在组件中导入 Rust 模块**",
    intro:
      "`skathi` crate 在你的程序中用独立线程运行整个引擎，`main` 仍由你控制。给 `impl` 块加上 `#[skathi::module]`，就能像下面的示例一样，从 `native:notes` 导入 Rust 方法。Rust 和引擎之间直接传值，无需转换为 JSON。用 `&[u8]` 就能原地读取应用中的字节。",
    types:
      "`pub fn` 同步返回结果，`#[task]` 在工作线程上运行并返回 Promise。通过 `on` 可以接收来自任意线程的事件。`sk types --exe` 从可执行文件读取模块信息，生成 `.d.ts` 类型声明。字段改名后，类型检查就能找出仍在使用旧名称的代码。还可以通过 C 库或 .NET SDK 嵌入同一引擎，后者支持带类型的 C# 模块。",
    guide: "嵌入指南",
    modules: "原生模块",
    dotnet: ".NET 宿主",
    notes: {
      search: "搜索笔记",
      count: "找到 {found} 条，共 {total} 条",
      generated: "由 sk types --exe 生成",
    },
    calls: {
      title: "实测原生调用耗时",
      intro:
        "在同一台电脑上，用三种框架分别构建同一个应用。按实际比例绘图时，Skathi 的条形宽度不足一个像素，因此显示为一个点。",
      add: "单次调用 add(a, b)",
      bytes: "向原生代码传递 1 MiB 数据",
      comparison: "对比 Skathi、Electron 和 Tauri",
    },
    builds: {
      title: "只打包需要的功能",
      intro:
        "每个子系统都对应一个 Cargo feature。关闭某项功能后，构建时就会排除相关的 crate，应用也能识别哪些功能不可用。例如，`navigator.gpu` 的值为 undefined，`<video>` 只显示空白框并发出一次警告。",
      defaults: {
        label: "启用全部默认功能",
        detail: "459 个 crate",
      },
      minimal: "361 个 crate",
      reduced: {
        label: "再启用 icu-root 和 no-devtools",
        detail: "仅保留 ICU 根区域设置，不含调试器",
      },
      note: "测试对象为 Windows x64 上采用 size 配置构建的最小宿主程序。",
    },
  },
} satisfies typeof en;
