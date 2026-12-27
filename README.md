# LaptopVBass-Core（LaptopVBass 算法）

**Zero-dependency Win64 VST 2.4 virtual bass & micro-speaker protection plugin written in pure Rust (`f64` DSP), built for Equalizer APO and laptop speakers.**

**零外部依赖的纯 Rust（`f64` 内部精度）Win64 VST 2.4 笔记本虚拟低音与扬声器保护插件，专为 Equalizer APO 与笔记本微型扬声器设计。**

> **Status / 当前版本：`0.2.4-alpha`** — Active algorithm research & iteration. / 算法持续演进中。
>
> 💡 **想要开箱即用的图形控制台、15 段 EQ 与自动校准？** 请使用配套桌面客户端 👉 **[`PoorSstudent/LaptopVBass`](https://github.com/PoorSstudent/LaptopVBass)**。

---

## 算法架构与参考文献 / Algorithms & References

全链路基于**零外部依赖纯 Rust（内部 `f64` 精度、音频线程零堆分配、RAII FTZ/DAZ 防非规格化数）**实现，固定 DSP 延迟 `11.00 ms`（`Pre-EQ 7.00 ms` + `Post-EQ 4.00 ms`），单核 `< 1%` CPU，支持一体运行或前后拆分夹入自定义 EQ：

1. **双子带阻尼解析相量虚拟低音与正交低波峰相位（Dual-Subband Damped Analytic-Phasor VBS & QuadPhase）**
   - 利用 2 节 1 阶全通 IIR Hilbert 正交对构造解析信号 $z = x_r + j x_i$，以阻尼归一化复数乘方代数合成 `H2–H5` 偶/奇次谐波（零直流偏置、无小信号死区失真）。
   - 将低频划分为深低音子带（`26 Hz` 起 4 阶 Chebyshev-II 低通）与上低音子带（`58–116 Hz` 平滑交叉），并采用正交低波峰相位（`QuadPhase`），相比零相位余弦可降低 `3.2–4.6 dB` 波峰因数以换取更高洁净声压裕量；结合 `ISO 226` 等响度律在小音量下维持低频听感平衡。
   - **参考文献**：Plomp (1967) [1]、Ritsma (1967) [2]、Terhardt (1974) [3]、Schroeder (1970) [4]、Larsen & Aarts (2004) [5]、Oo & Gan (2010) [6]、ISO 226 [7]。

2. **并行侧链语境门控、复音互调抑制与低色散带通整形（Context-Aware Sidechain, Polyphonic IMD Guard & Low-Dispersion Bandpass）**
   - 零延迟并行侧链（`28–80 Hz` 6 阶 Chebyshev-II 深低音锚点 + `120 ms` 节拍保持 + `380–1600 Hz` 人声共振峰/鼻音监测）自动区分鼓点/贝斯与纯人声、播客及独奏钢琴。
   - 结合复音拍频互调压制（IMD Guard，保护基频 `H2` 下限 `0.92`）、人声共振峰感知的 `H4/H5` 柔化避让（下限 `0.65`）、原生泛音残差避让（Residual Harmonic Deficit Guard，下限 `0.78`）与低色散 2 阶 Butterworth（BW2，`0.80×fc .. 2.60×fc`、`320–410 Hz`）后级带通及 `+3.0 dB` 主音锚点峰值，削减中频向上掩蔽与和弦互调浑浊感的同时进一步增强低音量感与体量。
   - **参考文献**：Zwicker & Fastl (2007) [8]、Schroeder, Atal & Hall (1979) [9]、Linkwitz (1976) [10]。

3. **阶次差分谐波衰减、底鼓瞬态激励与因果起音对齐（Differential Harmonic Decay & Percussive Time Alignment）**
   - 在双子带上采用双时间常数差分起音检测，使 `H2 / H3 / H4 / H5` 按阶次递减时间常数衰减（`60 / 20 / 11 / 7 ms`，呈现“起音清脆、延音温润”的乐器亮度包络），配合音符间微静音弹性（`+0.28 / -0.20`）、独立 `55–148 Hz` 底鼓瞬态激励分支（`0.8 ms` 快起音、`-48 dBFS` 门限、`m_frac⁴` 抗侧置误触发）及零损失相对湿声峰值守卫（`2.05×` 抑制多支路同相尖峰）。
   - 干声施加 `7.00 ms` 因果延时与合成低音起音凝聚对齐，全程零预振铃（Zero Pre-ringing）且严控群延迟处于低频可听阈值以内。
   - **参考文献**：Beauchamp (1982) [11]、Tilgner / SPL (1998) [12]、Blauert & Laws (1978) [13]、Liski, Mäkivirta & Välimäki (2021) [14]。

4. **因果冲程感知动态真基频延伸（Excursion-Aware Dynamic Fundamental Extension）**
   - 依据闭箱扬声器二阶振膜位移传递函数 $H_x(z; f_{\text{box}})$ 实时估算物理冲程裕量，在中低音量下于分频点附近温和释放扬声器真实物理低频下潜，逼近机械冲程上限时平滑回退交由虚拟低音承接。
   - **参考文献**：Small (1972) [15]、Klippel (2006) & IEC 62458 [16]。

5. **三级扬声器物理保护与 `4×` 多相真峰值砖墙限幅（Split-Band Excursion, RMS Thermal & 4× Polyphase True-Peak Limiter）**
   - **Stage 4A（LF 独立冲程保护，`2.00 ms` 前瞻）**：`10 Hz` 直流阻断 + 互补 LR4 分频，仅对低频段施加双模型位移限幅，人声与高频不产生抽吸。
   - **Stage 4B（慢速 RMS 热保护，$\tau = 2.0\text{ s}$）**：限制长时持续高能量低频输入，保护微型扬声器音圈。
   - **Stage 4C（`4×` 多相 49-Tap Kaiser 真峰值砖墙限幅，`2.00 ms` 前瞻，`-1.0 dBTP`）**：抑制采样间过冲（Inter-Sample Peaks），避免触发 Windows 系统 `CAudioLimiter` 抽吸。
   - **参考文献**：Small (1972) [15]、Klippel (2006) & IEC 62458 [16]、ITU-R BS.1770-4 [17]。

### 参考文献 / References

1. R. Plomp, *"Pitch of Complex Tones,"* J. Acoust. Soc. Am., vol. 41, no. 6, pp. 1526–1533, 1967.
2. R. J. Ritsma, *"Frequencies Dominant in the Perception of the Pitch of Complex Sounds,"* J. Acoust. Soc. Am., vol. 42, no. 1, pp. 191–198, 1967.
3. E. Terhardt, *"Pitch, Consonance, and Harmony,"* J. Acoust. Soc. Am., vol. 55, no. 5, pp. 1061–1069, 1974.
4. M. R. Schroeder, *"Synthesis of Low-Peak-Factor Signals and Binary Sequences with Low Autocorrelation,"* IEEE Trans. Info. Theory, vol. IT-16, no. 1, pp. 85–89, Jan. 1970.
5. E. Larsen and R. M. Aarts, *Audio Bandwidth Extension: Application of Psychoacoustics, Signal Processing and Loudspeaker Design*, Wiley, 2004.
6. N. Oo and W.-S. Gan, *"Analytical and Perceptual Evaluation of Nonlinear Devices for Virtual Bass System,"* Audio Engineering Society (AES) 128th Convention, 2010.
7. ISO 226:2003 / 2023, *Acoustics — Normal Equal-Loudness-Level Contours*.
8. E. Zwicker and H. Fastl, *Psychoacoustics: Facts and Models*, 3rd ed., Springer, 2007.
9. M. R. Schroeder, B. S. Atal, and J. L. Hall, *"Optimizing Digital Speech Coders by Exploiting Masking Properties of the Human Ear,"* J. Acoust. Soc. Am., vol. 66, no. 6, pp. 1647–1652, 1979.
10. S. H. Linkwitz, *"Active Crossover Networks for Noncoincident Drivers,"* J. Audio Eng. Soc., vol. 24, no. 1, pp. 2–8, Jan./Feb. 1976.
11. J. W. Beauchamp, *"Synthesis by Spectral Amplitude and 'Brightness' Matching of Analyzed Musical Instrument Tones,"* J. Audio Eng. Soc., vol. 30, no. 6, pp. 396–406, 1982.
12. R. Tilgner (SPL), *"Differential Envelope Technology — Transient Designer,"* US Patent 6,078,668, 1998.
13. J. Blauert and P. Laws, *"Group Delay Distortions in Electroacoustical Systems,"* J. Acoust. Soc. Am., vol. 63, no. 5, pp. 1478–1483, 1978.
14. J. Liski, A. Mäkivirta, and V. Välimäki, *"Audibility of Group Delay in Bass & Midrange Equalizers,"* J. Audio Eng. Soc., vol. 69, no. 7/8, 2021.
15. R. H. Small, *"Closed-Box Loudspeaker Systems—Part I: Analysis,"* J. Audio Eng. Soc., vol. 20, no. 10, pp. 798–808, Dec. 1972.
16. W. Klippel, *"Tutorial: Loudspeaker Nonlinearities—Causes, Parameters, Symptoms,"* J. Audio Eng. Soc., vol. 54, no. 10, pp. 907–939, Oct. 2006; and IEC 62458 (*Measurement of Large Signal Parameters*).
17. ITU-R Recommendation BS.1770-4, *Algorithms to Measure Audio Programme Loudness and True-Peak Audio Level*, International Telecommunication Union, 2015.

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
