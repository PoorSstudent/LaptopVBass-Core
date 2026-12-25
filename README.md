# LaptopVBass

**Zero-dependency Win64 VST 2.4 virtual bass & micro-speaker protection plugin written in pure Rust (`f64` DSP), built for Equalizer APO and laptop speakers.**

**零外部依赖的纯 Rust（`f64` 内部精度）Win64 VST 2.4 笔记本虚拟低音与扬声器保护插件，专为 Equalizer APO 与笔记本微型扬声器设计。**

> **Status / 当前版本：`0.1.0-alpha`** — Active algorithm research & iteration. / 算法持续演进中的早期版本。

---

## 核心特性 / Key Features

- **零外部依赖 & 静态 CRT（Zero Dependencies）**：纯 Rust 标准库 + Win32 原生界面（`520 × 276` 中英双语切换），不依赖 Steinberg SDK、JUCE 或 Visual C++ 运行库。
- **超低延迟 & 极低 CPU**：固定 DSP 延迟仅 **`8.00 ms`**（`384` 样本 @ `48 kHz`），单核 CPU 占用 `< 0.85%`（实测 Equalizer APO 全链运行无压力）。
- **干净门控（Clean Vocal / Ballad / Podcast Guard）**：并行 `0 ms` 延迟 `28–80 Hz` 6 阶切比雪夫 II 超低音锚点 + `220 ms` 半拍节奏记忆 + 人声共振峰 / 钢琴 / 鼻音门控，抒情慢歌、男中音、纯人声播客与独奏钢琴零浑浊误触。
- **全音量虚拟低音主导 + 通用低波峰错峰相位**：采用 `Universal QuadPhase H2..H5` 低波峰谐波合成 + 温和 SAM 冲程感知过渡带补暖，跨全四类笔记本扬声器（`85 / 110 / 150 / 180 Hz`）通用参数化工作。
- **三重微型扬声器保护（Speaker Guard）**：
  - **Stage 4A**：纯低频冲程前瞻限幅（仅保护低频，不抽吸人声高频）；
  - **Stage 4B**：`2.0 s` 慢速 RMS 热保护；
  - **Stage 4C**：`4×` 多相 49-tap Kaiser 真峰值砖墙限幅（`-1.0 dBTP` 零削波）。
- **灵活运行模式**：支持 **`前级+后级`（All-in-One）** 一键启用，也支持拆分为 **`前级 (Pre-EQ)` → 自定义 EQ → `后级 (Post-EQ)`** 串联使用。

---

## 快速安装 / Quick Install (Equalizer APO)

1. 从 [Releases](https://github.com/PoorSstudent/LaptopVBass/releases) 下载最新的 `LaptopVBass.dll`（或参考下方自行编译）。
2. 将 `LaptopVBass.dll` 复制到 Equalizer APO 插件目录：
   ```text
   C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll
   ```
3. **关键权限检查（Important for Windows Audio Service）**：确保 `NT AUTHORITY\LOCAL SERVICE` 对 `LaptopVBass.dll` 拥有**读取和执行 (`RX`)** 权限（管理员 PowerShell）：
   ```powershell
   icacls "C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll" /grant "NT AUTHORITY\LOCAL SERVICE:(RX)" /grant "BUILTIN\Users:(RX)"
   ```
4. 在 Equalizer APO Configuration Editor 中添加 VST plugin 并选择 `LaptopVBass.dll`，或直接参考 [config_example.txt](config_example.txt)。

---

## 参数说明 / Parameters

前端界面提供 6 个核心滑块（点击右上角 `English / 中文` 一键切换语言）：

| 参数 | 英文键名 | 默认值 | 范围 | 说明 |
|---|---|---:|---|---|
| **运行模式** | `Mode` | **前级+后级** | `前级+后级` / `前级` / `后级` | 一体化运行，或拆分夹住自定义 GraphicEQ |
| **低切 / 分频点** | `Cutoff` | **`120 Hz`** | `80 – 220 Hz` | 扬声器低频有效下限（`≥ 112 Hz` 自动启用双子带 + 底鼓激励） |
| **虚拟低音量** | `Bass` | **`100 %`** | 前端 `0 – 200 %` *(后端兼容至 `300 %`)* | 虚拟低音合成强度 |
| **低音音色倾斜** | `Warmth` | **`50 %`** | `0 – 100 %` | 偏低厚暖（侧重 `H2`），偏高拳感（侧重 `H3/H4`） |
| **音箱谐振点** | `BoxF0` | **`240 Hz`** | `120 – 650 Hz` | 扬声器闭箱谐振点（驱动冲程保护模型） |
| **振幅保护阈值** | `Protect` | **`-4.0 dBFS`** | `-18.0 – 0.0 dBFS` | 低频最大冲程门限，防止小喇叭打底破音 |

*(隐藏的后端 VST2 兼容参数：`IsoAdpt` 默认 `60%`、`Ceiling` 默认 `-1.00 dBTP`，均保留在标准 8 参数 VST2 ABI 中。)*

---

## 从源码编译与测试 / Build & Verify from Source

支持 Windows 64-bit **MSVC** 或 **MinGW GNU** 工具链（零外部 crate，离线即可编译）：

```powershell
# 1. 编译 Release VST2 DLL 与自动化测试工具
cargo build --release --lib
cargo build --release --bins

# 2. 复制为 VST2 插件文件名
New-Item -ItemType Directory -Path dist -Force | Out-Null
Copy-Item target\release\laptop_vbass.dll dist\LaptopVBass.dll -Force

# 3. 运行 21 项离线 DSP 验证套件（100% 静默）
.\target\release\dsp_verify.exe

# 4. 运行 13 项 Win64 VST2 宿主与 Win32 UI 端到端测试
.\target\release\vst2_host_test.exe dist\LaptopVBass.dll
```

> **提示（MinGW GNU + 非 ASCII 路径）**：若使用 `x86_64-pc-windows-gnu` 且项目位于中文路径下，建议先设置 `$env:CARGO_TARGET_DIR = "$env:TEMP\laptop_vbass_target"` 以避开 MinGW `ld` 的路径编码限制。

---

## License

Released under the [MIT License](LICENSE). Clean-room VST 2.4 ABI definitions with zero proprietary SDK code.
