# WeRead AI Companion（微信读书桌面 AI 陪读助手）

面向 Windows 桌面的轻量级 AI 陪读悬浮工具，交互体验参考「有道词典 / PopClip」——**在阅读界面直接点击任意段落，即时弹出悬浮问答卡片，结合上下文向自定义后端 AI 提问**。

特别针对 **腾讯应用宝电脑版运行安卓版微信读书**（GPU 图形渲染层、双栏排版、带读者划线虚线，常规 Windows UIA 划词无法取词）场景设计，同时天然兼容 PDF 阅读器、Kindle、电子书客户端等任意桌面阅读软件。

## 核心特性

- **多手势零入侵取段 / 划词**：
  - `Alt + 左键点击`：直接提取完整自然段（底层拦截按下与抬起事件，不误触翻页或弹出微信读书自带菜单）；
  - `Alt + 左键拖拽`：阅读流式精准划选任意字/词/句，自动将所在完整段落作为 `block_context` 携带，拖动中实时显示半透明选区预览；
  - `Alt + Shift + 左键点击`（或开启浮窗/托盘「叠加模式」后普通 `Alt + 左键`）：手动叠加多段（支持同页跨栏、多段及翻页后跨页叠加）；
  - **浮窗内二次划选聚焦**：在浮窗原文区鼠标划选任意词句，一键点击「聚焦所选词句」切换为精准划词模式。
- **双栏感知 + 跨栏断句智能续接**：自动区分左右双栏，按行距、缩进与标点边界还原完整自然段；当左栏末段未以句末标点结尾且右栏首段无首行缩进、字号一致时，默认自动无缝续接（正反向点击均支持，可随时开关）。
- **四层上下文与翻页帧缓存**：完整组装「聚焦词句 (`focus_text`) → 所属段落/叠加块 (`block_context`) → 整页上下文 (`page_context`) → 近页缓存 (`recent_pages`)」四层上下文；同一页连续点击/划词直接命中帧指纹缓存（0 OCR 延迟）。
- **双层高亮 Overlay + 贴边浮窗**：透明点击穿透覆盖层支持多块跨栏同时高亮，在精准划词模式下以醒目蓝/青色标出聚焦词句、柔和淡琥珀虚线框标出自动携带的完整段落上下文；浮窗支持单块移除、清空叠加、扩行微调、编辑纠错与图钉固定（Pin）。
- **开放后端协议（Phase 2）**：标准 OpenAI 兼容 SSE 流式接口，支持自定义后端 AI、本地模型（Ollama）或按需附带原图调用多模态模型。

## 推荐技术栈

- **桌面框架**：Tauri 2（Rust 原生层 + React/TypeScript 悬浮 UI）
- **Windows 系统集成**：`windows-rs`（`WH_MOUSE_LL` 全局鼠标钩子、Per-Monitor V2 DPI、WGC/DXGI 防黑屏截屏）
- **本地 OCR**：RapidOCR（PP-OCRv4 ONNX 常驻推理）为主，`Windows.Media.Ocr` 作为零依赖降级方案

## 文档导航

- [完整架构与核心模块设计文档](./docs/architecture.md)

## 实施路线

- **Phase 1（取段闭环 MVP）✅ 已完成**：全局 `Alt + 左键` 防穿透拦截 → Per-Monitor V2 DPI 与 WGC/PrintWindow 防黑屏截屏 → 本地 `Windows.Media.Ocr`（保留 `OcrEngine` Trait 与 RapidOCR 适配口）+ 双栏检测与双向段落聚类 + 同页帧指纹缓存 → 透明鼠标穿透高亮覆盖层（Overlay）+ 防出屏悬浮卡片（Popover）与上下扩行微调。
- **Phase 2（AI 陪读问答）**：接入后端 AI 流式问答、三层上下文（当前段 + 整页 + 近页）、快捷提问芯片与模型配置。
- **Phase 3（体验增强）**：接入 RapidOCR（PP-OCRv4 ONNX）模型、附带原图问多模态、问答一键导出 Markdown 读书笔记。

## 本地开发与运行（Windows）

### 环境要求
- Windows 10/11（需安装简体中文 OCR 语言包，系统默认已带 `zh-Hans-CN`）
- Node.js 20+、Rust（`x86_64-pc-windows-msvc`）与 Visual Studio C++ Build Tools
- Microsoft Edge WebView2 Runtime

### 常用命令

```powershell
# 安装前端依赖
npm install

# 启动开发模式（启动系统托盘与全局 Alt + 左键监听）
npm run tauri dev

# 运行 Rust 单元测试（含双栏聚类、防出屏锚点、帧指纹与真实 Windows.Media.Ocr 端到端测试）
cd src-tauri
cargo test

# 一键构建完整 Windows 安装包与便携包（输出至 release-artifacts/）
npm run build:release
```

## 版本号机制与 GitHub Actions 自动发布

项目以根目录的 [`VERSION`](./VERSION) 文件作为唯一版本号来源（遵循 SemVer，如 `0.1.0`、`0.2.0-beta.1`），并通过 [`scripts/version.mjs`](./scripts/version.mjs) 自动同步至 `package.json`、`package-lock.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 与 `src-tauri/Cargo.lock`。

### 日常发版流程（改版本号即自动发布）

```powershell
# 方式 1（推荐）：一行命令递增版本号并同步所有配置文件
npm run version:bump -- patch      # 0.1.0 -> 0.1.1（也支持 minor / major / 0.2.0-beta.1）

# 方式 2：直接修改根目录 VERSION 文件后同步
npm run version:sync

# 校验各文件版本号是否一致
npm run version:check
```

将包含版本号变更的提交推送（或合并 PR）到 `main` 分支后，[`.github/workflows/release.yml`](./.github/workflows/release.yml) 会自动执行：
1. **版本变更检测**：读取 `VERSION`（兼容直接修改 `package.json` 版本号）并校验对应 tag `v<版本号>` 是否已存在；若未变化则快速跳过，不重复发版。
2. **自动构建与测试**：同步所有配置文件版本号 → 前端 TypeScript/Vite 构建 → `cargo test` 单元测试 → `tauri build` 生成 Windows 安装包。
3. **自动创建 Tag 并发布 GitHub Release**：上传以下产物并自动生成 Release Notes（含 `-` 后缀的版本自动标记为 Pre-release）：
   - `WeRead-AI-Companion_<version>_x64-setup.exe`（NSIS 中文/英文安装程序）
   - `WeRead-AI-Companion_<version>_x64.msi`（MSI 安装程序）
   - `WeRead-AI-Companion_<version>_x64-portable.zip`（免安装绿色便携包）
   - `SHA256SUMS.txt`（产物校验和）

此外，[`.github/workflows/ci.yml`](./.github/workflows/ci.yml) 会在 PR 及非 `main` 分支推送时自动执行版本号一致性校验、前端构建与 Rust 测试。

### Phase 1 使用方式
1. 启动后应用常驻 Windows 系统托盘（右键托盘图标可暂停/启用监听、切换「全部窗口 / 仅阅读器白名单」、一键开关「叠加模式」与「跨栏断句续接」、打开双栏演示段落或退出）。
2. 在微信读书（腾讯应用宝电脑版）或任意阅读窗口中支持以下零穿透手势：
   - **`Alt + 左键点击`**：命中完整自然段（双栏左末段断句默认自动无缝续接右栏首段）；
   - **`Alt + 左键拖拽`**：精准划选任意字/词/句（支持单行、跨多行与跨左右双栏），自动附带所属完整段落作为 `block_context`；
   - **`Alt + Shift + 左键点击`**：多段叠加（支持同页跨栏与翻页跨页叠加）；也可打开浮窗顶部或托盘的「叠加模式」开关，单手 `Alt + 左键` 连续叠加。
3. 命中内容会通过透明覆盖层双层高亮，并在工作区安全位置弹出悬浮卡片；在卡片内可直接鼠标划选词句「聚焦所选词句」、移除单个叠加块/清空叠加、「上扩一行 / 下扩一行」微调边界、复制/纠错原文、图钉固定（Pin）或按 `Esc` 隐藏。

