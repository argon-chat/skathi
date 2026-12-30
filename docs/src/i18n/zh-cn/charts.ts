import { comparisonCharts } from "../../data/comparison";
import type en from "../en/charts";

const labels = {
  lower: "越低越好",
  higher: "越高越好",
  separate: "各组分别采用独立的线性刻度。",
  separateWidened: "各组分别采用独立的线性刻度。为便于查看，最短的条形已适当加宽。",
  widened: "图表采用线性刻度。为便于查看，最短的条形已适当加宽。",
  group: "分组",
  item: "项目",
  value: "数值",
  size: {
    title: "Windows 上的应用体积",
    disk: "磁盘占用",
    download: "尚未安装运行时的设备需要下载的数据量",
    skathi: "单个 exe 文件",
    electron: "含 73 个文件的目录",
    tauri: "单个 exe 文件和 WebView2",
  },
  runtimes: {
    title: "Skathi 在 Windows x64 上的内存占用（3 次启动的中位数）",
    resident: "空闲时的专用工作集",
    total: "空闲时的总工作集",
    commit: "空闲时的专用提交量",
    jit: "JavaScriptCore JIT",
    aot: "JavaScriptCore AOT（旧版）",
    mini: "Mini AOT",
  },
  calls: {
    title: "原生调用耗时（5 次测试的中位数）",
    add: "单次调用 `add(a, b)`",
    bytes: "向原生代码传递 1 MiB 数据",
    skathi: "同一进程内调用",
    electron: "通过 IPC 调用主进程",
    tauri: "通过 IPC 调用应用进程",
  },
} satisfies typeof en;

export const measurements = comparisonCharts(labels);
export default labels;
