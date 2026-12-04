# WeRead AI Companion — 架构与核心模块设计文档

> 目标：在 Windows 桌面上为微信读书（尤其是运行于腾讯应用宝电脑版的安卓双栏界面）构建类似「有道词典」的悬浮 AI 陪读助手——**点击某一段落，即可结合上下文向后端 AI 提问并获得流式解答**。

---

## 1. 背景与核心问题定义

### 1.1 目标场景特征
在 Windows 上通过**腾讯应用宝电脑版**运行安卓版微信读书时，界面具备以下显著特征：
1. **非原生文本控件**：正文由安卓容器内的 GPU 渲染管线输出到桌面画面，Windows 传统的 `UI Automation (UIA)` / `MSAA` 取词接口无法读取正文文本。
2. **双栏平板排版**：屏幕通常分为左页、右页两栏，中间有明显空白中缝；若直接按全屏 `Y` 坐标排序 OCR 行，容易把左栏与右栏同行文字错误拼接。
3. **视觉干扰元素**：正文包含其他读者的虚线下划线、顶部/底部导航条、右侧应用宝工具条以及右下角浮动功能按钮。
4. **点击冲突**：直接在阅读区左键点击会触发翻页或呼出微信读书自身工具栏，必须通过修饰键 + 底层事件拦截隔离交互。

### 1.2 方案选择：为什么选「桌面浮窗 + Alt 点击 + 本地 OCR 段落聚类」

| 方案 | 交互体验 | 兼容性与安全性 | 结论 |
|---|---|---|---|
| **桌面浮窗 + Alt 点击 + 本地 OCR 段落聚类** | 点一下即可选中整段并提问，接近原生词典 | 零入侵、不改包、不封号；通用于应用宝/PDF/Kindle | **✅ 首选方案** |
| 点击截图直传多模态大模型（VLM） | 同样点一下触发 | 每次提问都要传图，首字延迟和 Token 成本偏高；适合作为“遇图表/公式时附带原图”的增强兜底 | 补充能力 |
| 监听剪贴板 | 需先手动长按划选再点复制 | 受微信读书复制字数/出处限制，交互割裂 | 备选 |
| 微信读书网页版 + 浏览器插件 | 网页内交互丝滑 | 放弃安卓版双页与笔记体验，且需持续适配网页 Canvas 反爬 | 不符合当前使用习惯 |

---

## 2. 技术栈选型（Tauri 2 vs Electron）

优先推荐 **Tauri 2（Rust + React/TypeScript）**，Electron 作为纯前端团队的备选方案：

| 评估项 | Tauri 2（Rust + WebView2）⭐推荐 | Electron（Node + Chromium） |
|---|---|---|
| **常驻内存占用** | ~30–60 MB，适合长时间挂在托盘陪读 | ~150–250 MB |
| **Windows 底层 API 调用** | 通过 `windows-rs` 直接调用 Win32/WinRT（鼠标钩子、DPI、WGC 截屏、`Windows.Media.Ocr`），无原生插件编译地狱 | 需依赖 `uiohook-napi` 等原生 addon，跨版本 `node-gyp` 维护成本高 |
| **本地 OCR 集成** | 可在 Rust 内用 `ort` (ONNX Runtime) 直跑 RapidOCR，或按需起轻量本地 Sidecar | 一般需外挂 Python/Rust 本地 HTTP/IPC Sidecar |
| **多悬浮窗口能力** | 原生支持透明、无边框、置顶、鼠标穿透多窗口 | 同等支持 |
| **安装包体积** | 极小（本体几 MB + 可选 ONNX 模型 ~15 MB） | 较大（~80–120 MB 起） |

---

## 3. 端到端交互链路与时延预算

```text
用户按住 Alt 并左键点击阅读区某一段
  │
  ├─ [1. 全局输入拦截]  (< 1 ms)
  │    WH_MOUSE_LL 捕获 Alt + WM_LBUTTONDOWN
  │    命中目标窗口白名单 → 记录物理坐标 (mx, my) 并吞掉事件（防误触翻页）
  │
  ├─ [2. 窗口定位与截屏]  (~15 ms)
  │    WindowFromPoint → 顶层窗口 HWND 与物理矩形 (wx, wy, ww, wh)
  │    WGC / DXGI 截取目标窗口图像 → 计算缩略图帧指纹 Hash
  │
  ├─ [3. 翻页缓存判定]
  │    ├─ Hash 差异 ≤ 阈值（同一页）──► 直接复用内存中的 OCR 行框与段落索引 (~1 ms)
  │    └─ Hash 差异 > 阈值（已翻页）──► 执行本地 OCR + 双栏段落聚类 (~150–300 ms)
  │                                     同时将上一页文本推入「近页上下文环形缓存」
  │
  ├─ [4. 坐标命中与视觉反馈]  (~10 ms)
  │    相对坐标 (rx, ry) = (mx - wx, my - wy) 命中对应段落 P
  │    ├─ Overlay 透明窗口：在段落 P 的合并包围盒外绘制柔和半透明高亮框
  │    └─ Popover 问答浮窗：计算屏幕安全锚点并弹出，展示段落 P 摘要 + 快捷提问 + 输入框
  │
  └─ [5. AI 后端流式问答]  (首字 ~300–800 ms，取决于模型)
       组装「当前段 + 整页文本 + 近页记忆 + 用户问题」→ SSE 流式渲染 Markdown 回答
```

### 关键性能设计：页面指纹缓存
用户在阅读同一页时，常常会对不同段落连续提问 2–3 次。每次截屏后，将正文阅读区缩放为 `64 × 64` 灰度图计算差异哈希（dHash / 平均像素差 MAD）：
- 若与上一帧差异低于阈值（未翻页、仅鼠标位置或微弱高亮变化），**直接跳过 OCR**，直接用点击坐标检索已缓存的段落树，实现 **20ms 内瞬时弹出**。
- 若判定翻页，自动归档上一页全文到 `recent_pages`（保留最近 2–3 页）并刷新当前页 OCR 索引。

---

## 4. 五大核心模块详细设计

### 4.1 全局触发与防穿透（`input_hook`）
- **监听方式**：在独立原生线程安装 Windows 低级鼠标钩子 `SetWindowsHookExW(WH_MOUSE_LL, ...)`（配合消息循环，注意回调内禁止做耗时操作，耗时逻辑立即通过 channel 派发给工作线程，否则系统会卸载钩子）。
- **触发条件**：
  - 默认：`GetAsyncKeyState(VK_MENU) < 0`（左/右 `Alt` 按下）+ `WM_LBUTTONDOWN`；
  - 备选模式：支持全局快捷键（如 `Ctrl + Shift + Q`）临时开启“单次点选态”，点完自动退出，避免单手操作不便。
- **窗口过滤（可选白名单）**：支持默认全桌面可用，或配置仅在指定进程/窗口标题生效（例如应用宝、微信读书、PDF 阅读器），避免干扰 IDE/浏览器中的 `Alt + 点击` 快捷键（如跳转到定义）。
- **防穿透**：满足触发条件时在钩子回调直接返回非零值（拦截按下与对应的抬起事件），确保微信读书不会收到本次点击，不触发翻页也不弹出原生菜单。

### 4.2 DPI 感知与防黑屏截屏（`capture`）
- **DPI 统一**：在 Windows Manifest 中强制启用 `PerMonitorV2` DPI Awareness。钩子拿到的鼠标坐标是物理像素，`DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` 拿到的窗口矩形也是物理像素，全程在物理像素下完成裁剪和 OCR 坐标计算；仅在定位 Tauri/Electron 前端窗口时除以目标显示器的 `scale_factor`。
- **防黑屏捕获策略**：
  1. **首选 Windows Graphics Capture (WGC)** 或 **DXGI Desktop Duplication**：能够稳定捕获应用宝的 DirectX / OpenGL 硬件加速渲染画面。
  2. **兜底 `PrintWindow(hwnd, hdc, PW_RENDERFULLCONTENT)`**：当 WGC 不可用时降级。
- **版面噪点裁剪**：
  - 针对应用宝 + 微信读书界面，允许在配置中设置安全边距（或自动检测内容区）：裁掉顶部标题栏/工具栏、底部翻页栏、右侧应用宝侧边工具条，并过滤掉右下角面积小且文本极短的浮动按钮（如 `AI`、`听`）。

### 4.3 本地 OCR 与双栏段落聚类算法（`ocr_engine` + `paragraph_cluster`）

#### OCR 引擎选型
1. **主力：RapidOCR（PP-OCRv4 Mobile ONNX）**
   - 常驻进程/常驻推理会话（避免冷启动），单页双栏约 150–350ms（CPU）。
   - 对中文竖/横排版、标点以及微信读书中的**虚线下划线**鲁棒性远高于系统内置 OCR。
   - 输出每行文本框 `OcrLine { text, bbox: [x1, y1, x2, y2], score }`。
2. **轻量降级：Windows 内置 OCR（`Windows.Media.Ocr`）**
   - 无需额外下载模型，安装包零增长，单页约 80–150ms；在虚线密集页面偶尔丢标点，适合作为“极简模式”或离线备选。

#### 双栏检测与段落聚类算法
这是决定“点一段就能精准拿到整段”体验的核心模块，分四步执行：

1. **坐标映射与噪点过滤**
   - 将全局点击点转换为图像相对坐标 `(rx, ry)`。
   - 过滤明显不属于正文的低置信度碎片及窗口边缘工具栏文本。

2. **左右双栏自动切分（Column Detection）**
   - 计算剩余文本行在水平方向 `[0, width]` 上的投影直方图（每个行框在 `[x1, x2]` 覆盖区间加权）。
   - 若在水平中段 `[0.35 * width, 0.65 * width]` 存在宽度大于阈值（例如 `>= 3% * width`）的零覆盖空白沟槽，且沟槽左右两侧均存在较多有效文本行，则判定为**双栏排版**，记录分栏线 `split_x`。
   - 根据 `rx < split_x` 判定点击落在左栏还是右栏，后续聚类仅在目标栏内执行（整页上下文按“左栏从上到下 → 右栏从上到下”顺序拼接）。

3. **同行碎片归并（Line Merging）**
   - 同一行内偶尔会因标点、英文/数字或虚线中断被 OCR 切成两段；将垂直重叠率 `overlap_y / min(h1, h2) > 0.6` 且水平间距正常的文本块按 `x1` 从左到右合并为一个逻辑行。

4. **从命中行向两端扩展聚成自然段（Paragraph Expansion）**
   - 定位点击点 `(rx, ry)` 落入的逻辑行 `idx`（若点在行间距空白处，则取垂直距离小于 `1.2 * line_height` 且最近的逻辑行）。
   - 统计本栏所有正文行的：
     - 中位数行高 `H`
     - 常规行间距 `G`（相邻行 `y1[i+1] - y2[i]` 的下四分位或众数，排除明显大段距）
     - 栏左边界 `col_left`（各行 `x1` 的 10% 分位数）与栏右边界 `col_right`（各行 `x2` 的 90% 分位数）
     - 估算单字宽度 `char_w ≈ H`
   - 从 `idx` **向上**与**向下**逐行判断是否属于同一段落，遇到以下任意边界条件即停止扩展：

```text
判断相邻两行 (upper, lower) 之间是否存在段落边界：
  1. 段间距跳变：
       gap = lower.y1 - upper.y2
       if gap > max(1.55 * G, 0.55 * H) -> 分段
  2. 字号突变（如章节标题 vs 正文）：
       if abs(lower.height - upper.height) > 0.35 * H -> 分段
  3. 首行缩进特征（中文常见两字缩进）：
       if (lower.x1 - col_left) >= 1.3 * char_w -> lower 为新段首行，分段
  4. 段末短行特征（如微信读书段间无缩进、但段末常不满行）：
       upper_short = (col_right - upper.x2) >= 2.2 * char_w
       upper_ends_sentence = upper.text 末尾属于 {。, ？, ！, ”, 』, …, ., ?, !}
       if upper_short and upper_ends_sentence -> upper 为段尾，分段
```

- 最终得到：
  - `paragraph_text`：合并后的完整段落文本；
  - `paragraph_bbox`：段落所有行的最小外接矩形（供 Overlay 高亮与 Popover 定位）；
  - `line_range`：起止行索引（便于用户在浮窗里点“↑ 扩一行 / ↓ 扩一行”微调边界）。

### 4.4 双悬浮窗口 UI 设计（`Overlay` + `Popover`）

1. **高亮覆盖层（`Overlay`）**
   - 属性：`decorations: false`、`transparent: true`、`alwaysOnTop: true`、`skipTaskbar: true`、`ignoreCursorEvents: true`。
   - 在命中段落 `paragraph_bbox` 处绘制柔和圆角矩形半透明高亮（例如淡琥珀/淡蓝色边框），随问答浮窗打开显示、关闭时淡出。

2. **陪读问答卡片（`Popover`）**
   - **智能锚点定位**：优先显示在命中段落的**另一侧空白/相邻栏边缘**或**段落正下方**，自动读取所在显示器工作区矩形（WorkArea），确保窗口永不溢出屏幕边缘或被任务栏遮挡。
   - **核心界面区块**：
     - **顶部引用区**：折叠展示命中的段落原文（默认展示前 2 行，点击展开全文；支持「向上/向下扩选一段」和「编辑纠错」以防个别 OCR 错字）。
     - **快捷提问芯片**：一键触发高频陪读指令，可自定义配置：
       - `通俗解释` / `提炼核心论点` / `举个现实案例` / `结合前文解释` / `批判性思考`
     - **流式问答区**：Markdown + 代码/引用块渲染，支持多轮追问、复制回答、一键保存为读书笔记。
     - **底部输入栏**：输入框 + 发送按钮 + **「附带原图问多模态」开关**（针对图表/公式/复杂排版兜底）。
     - **窗口控制**：`Pin（图钉固定）` 按钮（Pin 后可拖拽/停靠屏幕侧边，切换窗口不自动隐藏；未 Pin 时按 `Esc` 或点击外部自动收起）。

### 4.5 后端 AI 协议与三层上下文组装

读书场景下，单一段落往往充满代词与承上启下的指代关系（例如“他”、“这种交流活动”、“那个结论”）。发送给后端 AI 的请求统一组织三层上下文：

```json
{
  "book_hint": "可选：从窗口标题或用户手动填写的当前书名",
  "selected_paragraph": "用户点击命中的目标段落原文",
  "page_context": "当前页双栏按阅读顺序拼接的完整 OCR 文本",
  "recent_pages": [
    "上一页 OCR 文本（按 token 上限截断）"
  ],
  "question": "用户输入的问题或点击的快捷 Prompt",
  "messages": [
    { "role": "user", "content": "..." },
    { "role": "assistant", "content": "..." }
  ],
  "attachments": {
    "crop_image_base64": "可选：仅在用户开启「附带原图」时附带局部截图"
  }
}
```

- **System Prompt 建议要点**：
  - 明确角色为“陪读助手”，回答聚焦 `selected_paragraph`，仅用 `page_context` 与 `recent_pages` 消解指代、补充背景，避免答非所问；
  - 默认输出精炼清晰（先给直觉结论，再展开解释或举例），避免长篇大论遮挡阅读节奏；
  - 若识别文本疑似有 OCR 错别字，根据上下文自动合理纠偏并简要提示。
- **传输协议**：标准 `POST` + `text/event-stream (SSE)`，默认兼容 OpenAI `/v1/chat/completions`，同时允许指向用户自建的陪读后端服务（便于后续扩展整本书向量检索 RAG、生词本与笔记同步到 Obsidian/Notion）。

---

## 5. 工程目录结构规划（Tauri 2）

```text
weread-ai-companion/
├── README.md
├── docs/
│   └── architecture.md              # 本设计文档
├── src/                             # 前端（React + TypeScript + Tailwind）
│   ├── windows/
│   │   ├── PopoverApp.tsx           # 悬浮问答卡片主窗口
│   │   ├── OverlayApp.tsx           # 透明段落高亮层窗口
│   │   └── SettingsApp.tsx          # 托盘设置（快捷键、模型接口、Prompt 模板）
│   ├── components/
│   │   ├── QuoteHeader.tsx          # 命中段落折叠/微调/编辑条
│   │   ├── QuickActions.tsx         # 快捷提问芯片栏
│   │   └── ChatStream.tsx           # Markdown 流式对话与多轮追问
│   └── services/
│       └── aiClient.ts              # SSE 流式请求 + 自定义后端/OpenAI 适配器
└── src-tauri/                       # Rust 原生后端
    └── src/
        ├── main.rs                  # Tauri 应用入口、托盘与多窗口初始化
        ├── input_hook.rs            # WH_MOUSE_LL Alt+点击监听与防穿透拦截
        ├── capture.rs               # DPI 转换、WGC/DXGI 截屏与帧指纹缓存
        ├── ocr/
        │   ├── mod.rs               # 统一 OCR Trait（RapidOCR / Windows OCR）
        │   ├── rapid_ocr.rs         # ONNX Runtime 常驻推理实现
        │   └── win_ocr.rs           # Windows.Media.Ocr 零依赖实现
        ├── paragraph_cluster.rs     # 双栏切分、同行归并与双向段落扩展算法
        ├── context_store.rs         # 当前页索引与近页滑动缓存
        └── window_manager.rs        # 高亮层同步与 Popover 防出屏智能定位
```

---

## 6. Windows 常见工程坑点与规避策略

| 潜在坑点 | 原因 | 规避方案 |
|---|---|---|
| **截屏变黑屏** | 应用宝渲染区为 GPU/OpenGL 加速表面，旧版 GDI `BitBlt` 抓不到帧缓冲 | 优先使用 WGC (`Windows.Graphics.Capture`) 或 DXGI Desktop Duplication，不用纯 `BitBlt` |
| **点击坐标与高亮框错位** | Windows 多屏/高分屏存在 125%/150%/200% 缩放 | 启用 `Per-Monitor V2 DPI Aware`，原生层全程物理像素计算，仅在传给 WebView 窗口坐标时除以该屏 `scale_factor` |
| **点击同时触发微信读书翻页** | 鼠标事件透传到了底层应用宝窗口 | 在 `WH_MOUSE_LL` 钩子中命中 `Alt + 左键` 时同步吞掉 `WM_LBUTTONDOWN` 与对应 `WM_LBUTTONUP` |
| **管理员权限窗口无法拦截** | 若应用宝以管理员权限运行，普通权限进程的低级钩子收不到其事件（UIPI 限制） | 检测前台目标进程提权状态并给出托盘提示，按需以同等权限启动陪读助手 |
| **划线虚线干扰 OCR** | 微信读书热门划线在字脚下方有密集虚线 | 优先选用 PP-OCRv4（实测对虚线抗干扰好）；必要时可做轻微形态学/颜色滤波预处理 |
| **低级钩子卡顿被系统卸载** | 在 `WH_MOUSE_LL` 回调内同步截屏/OCR 超时（> 300ms） | 钩子线程只做坐标采集与事件拦截，立刻通过无阻塞 channel 发给后台异步任务线程处理 |

---

## 7. 分阶段 MVP 实施路线

### Phase 1：取段闭环 MVP（验证核心链路）
- [ ] 初始化 Tauri 2（Rust + React/TS）工程与系统托盘。
- [ ] 实现 `WH_MOUSE_LL` 全局 `Alt + 左键` 拦截（防穿透）与目标窗口 WGC 截屏。
- [ ] 接入本地 OCR（先跑通 `Windows.Media.Ocr` 或 RapidOCR ONNX）并落地双栏段落聚类算法。
- [ ] 点击段落后弹出最小无边框浮窗，正确显示命中的完整自然段，并用 `Overlay` 高亮对应区域。

### Phase 2：AI 陪读与上下文问答
- [ ] 接入后端 AI（OpenAI 兼容接口 + 自定义后端地址/Key 配置 + SSE 流式渲染）。
- [ ] 实现三层上下文组装（当前段 + 整页 + 近页缓存）与预设快捷提问芯片。
- [ ] 支持多轮追问、段落微调（扩选上下行/编辑错字）与图钉固定（Pin）。

### Phase 3：体验打磨与扩展
- [ ] 上线页面帧指纹缓存（同页 0 延迟命中）。
- [ ] 增加「附带局部原图」选项，支持图表/公式场景直调多模态模型。
- [ ] 增加阅读问答历史记录与一键导出 Markdown 读书笔记（支持按书名归档）。
