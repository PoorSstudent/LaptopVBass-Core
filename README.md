# LaptopVBass-Core（LaptopVBass 算法）

**Zero-dependency Win64 VST 2.4 virtual bass & micro-speaker protection plugin written in pure Rust (`f64` DSP), built for Equalizer APO and laptop speakers.**

**零外部依赖的纯 Rust（`f64` 内部精度）Win64 VST 2.4 笔记本虚拟低音与扬声器保护插件，专为 Equalizer APO 与笔记本微型扬声器设计。**

> **Status / 当前版本：`0.2.2-alpha`** — Active algorithm research & iteration. / 算法持续演进中。
>
> 💡 **想要开箱即用的图形控制台、15 段 EQ 与自动校准？** 请使用配套桌面客户端 👉 **[`PoorSstudent/LaptopVBass`](https://github.com/PoorSstudent/LaptopVBass)**。

---

## 核心特性 / Key Features

- **零依赖纯 Rust**：内部 `f64` 精度，固定 `8 ms` 延迟，单核 `< 1%` CPU，自带轻量中英界面。
- **心理声学虚拟低音**：针对笔记本小喇叭低频滚降，通过缺失基频与低波峰谐波合成补足低音听感。
- **人声与慢歌防误触**：自动区分鼓点/贝斯与纯人声，听抒情歌、播客、独奏钢琴时保持干净不浑浊。
- **微型喇叭防破音**：低频独立冲程限制、热保护与 `-1.0 dBTP` 真峰值限幅，保护喇叭且不压人声。
- **灵活串联**：默认`前级+后级`一体运行，也可拆成前级、后级夹入自定义 EQ。

---

## 快速安装 / Quick Install (Equalizer APO)

1. 从 [Releases](https://github.com/PoorSstudent/LaptopVBass-Core/releases) 下载最新的 `LaptopVBass.dll`（或参考下方自行编译）。
2. 将 `LaptopVBass.dll` 复制到 Equalizer APO 插件目录：
   ```text
   C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll
   ```
3. **关键权限检查（Important for Windows Audio Service）**：确保 `NT AUTHORITY\LOCAL SERVICE` 对 `LaptopVBass.dll` 拥有**读取和执行 (`RX`)** 权限（管理员 PowerShell）：
   ```powershell
   icacls "C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll" /grant "NT AUTHORITY\LOCAL SERVICE:(RX)" /grant "BUILTIN\Users:(RX)"
   ```
4. 在 Equalizer APO Configuration Editor 中添加 VST plugin 并选择 `LaptopVBass.dll`，或直接参考 [config_example.txt](config_example.txt)。

### 避免与其它音效软件串联（重要）

- **原厂音效（DTS / Dolby / Nahimic / Realtek / MaxxAudio）**：打开 Equalizer APO 的 `Configurator` → 选中扬声器 → 勾选 `Troubleshooting options` → 安装模式选 `SFX/EFX` 并**取消勾选 `Use original APO`**（Pre-mix / Post-mix 均取消）；同时在 Windows 声音属性里关闭`空间音效`（保持`音频增强`开启）。
- **虚拟声卡类软件（FxSound / Boom 3D / Sonar 等）**：Windows 默认播放设备改回物理扬声器（如 `Realtek Audio`），关闭此类软件自启；若使用 Peace GUI，确认 `config.txt` 没有重复挂载。
- **播放器自带音效**：关闭音乐/视频播放器内的均衡器、低音增强或响度均衡，保持原声输出。

---

## AI Agent 一键安装提示词 / Auto-Install Prompt for AI Agents

如果你在使用支持终端操作的 AI Agent（如 Antigravity、Claude Code、Codex、Cursor 等），可以直接复制下面这段提示词发给它，让它帮你完成下载、权限配置、防串联检查与静默验收：

````markdown
请帮我在当前 Windows 64 位电脑上安全安装并配置 LaptopVBass 算法（https://github.com/PoorSstudent/LaptopVBass-Core），严格按以下步骤执行：

1. **环境检查与备份**
   - 检查 `C:\Program Files\EqualizerAPO\` 是否已安装 Equalizer APO；若未安装，先停下来指导我安装 Equalizer APO 再继续。
   - 若已存在 `C:\Program Files\EqualizerAPO\config\config.txt`，先完整备份到桌面或同级备份文件，绝不直接覆盖丢失我原有的 EQ。

2. **获取并校验 `LaptopVBass.dll`**
   - 从 `https://github.com/PoorSstudent/LaptopVBass-Core/releases/latest` 下载最新的 `LaptopVBass.dll` 与 `SHA256SUMS.txt` 并校验 SHA-256（若网络受限或无预编译包，可克隆仓库并用 `cargo build --release --lib` 本地编译）。
   - 通过标准管理员权限（UAC）复制到 `C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll`，并执行：
     `icacls "C:\Program Files\EqualizerAPO\VSTPlugins\LaptopVBass.dll" /grant "NT AUTHORITY\LOCAL SERVICE:(RX)" /grant "BUILTIN\Users:(RX)"`

3. **防串联体检（只检查并提示，不擅自卸载软件）**
   - 检查当前 Windows 默认播放设备是否为物理扬声器（若检测到 FxSound / Boom 3D / Sonar / Voicemeeter 等虚拟声卡，提醒我切回物理扬声器并关闭自启）。
   - 检查当前扬声器是否仍挂载原厂 OEM APO（DTS / Dolby / Nahimic / Realtek 等）；若未绕过，指导我在 Equalizer APO `Configurator` 中选 `SFX/EFX` 并取消勾选 `Use original APO`（Pre-mix 与 Post-mix），同时提醒我关闭 Windows 空间音效与音乐播放器自带音效。
   - 检查 `config.txt` 及所有 `Include:` 文件（如 `peace.txt`），确保没有重复加载 `LaptopVBass.dll`。

4. **写入配置（默认：前级+后级、低切 120 Hz、虚拟低音量 100%）**
   - 若我原来没有自定义 GraphicEQ，直接写入默认一体模式：
     `VSTPlugin: Library LaptopVBass.dll Mode 0 Cutoff 0.286 Bass 0.333 Warmth 0.500 BoxF0 0.226 Protect 0.778`
   - 若我已有自定义 GraphicEQ，请把我的 GraphicEQ 夹在 `Mode 0.5`（前级）与 `Mode 1.0`（后级）两个 `LaptopVBass.dll` 实例之间，不要删掉我的 EQ 曲线。

5. **静默验收**
   - 运行 `"C:\Program Files\EqualizerAPO\Benchmark.exe" -l 5 -r 48000 -c 2 --nopause` 验证 `LaptopVBass.dll` 加载正常、单核 CPU 占用合理、最大输出 `<= -1.0 dB` 无削波，跑完删除临时生成的 `%TEMP%\testout.wav`。
   - 完成后向我汇报安装结果、校验哈希、Benchmark 数据，以及防串联检查发现的待处理项。
````

---

## 参数说明 / Parameters

前端界面提供 6 个核心滑块（点击右上角 `English / 中文` 一键切换语言）：

| 参数 | 英文键名 | 默认值 | 范围 | 说明 |
|---|---|---:|---|---|
| **运行模式** | `Mode` | **前级+后级** | `前级+后级` / `前级` / `后级` | 一体运行，或拆成前/后级夹入自定义 GraphicEQ |
| **低切 / 分频点** | `Cutoff` | **`120 Hz`** | `80 – 220 Hz` | 扬声器低频有效下限 |
| **虚拟低音量** | `Bass` | **`100 %`** | 前端 `0 – 200 %` *(后端兼容至 `300 %`)* | 虚拟低音合成强度 |
| **低音音色倾斜** | `Warmth` | **`50 %`** | `0 – 100 %` | 偏低厚暖，偏高紧凑有弹性 |
| **音箱谐振点** | `BoxF0` | **`240 Hz`** | `120 – 650 Hz` | 扬声器箱体谐振点，用于冲程保护计算 |
| **振幅保护阈值** | `Protect` | **`-4.0 dBFS`** | `-18.0 – 0.0 dBFS` | 低频冲程保护门限，防止小喇叭过载破音 |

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

# 3. 运行 24 项离线 DSP 验证套件（100% 静默）
.\target\release\dsp_verify.exe

# 4. 运行 13 项 Win64 VST2 宿主与 Win32 UI 端到端测试
.\target\release\vst2_host_test.exe dist\LaptopVBass.dll
```

> **提示（MinGW GNU + 非 ASCII 路径）**：若使用 `x86_64-pc-windows-gnu` 且项目位于中文路径下，建议先设置 `$env:CARGO_TARGET_DIR = "$env:TEMP\laptop_vbass_target"` 以避开 MinGW `ld` 的路径编码限制。

---

## License

Released under the [MIT License](LICENSE). Clean-room VST 2.4 ABI definitions with zero proprietary SDK code.
