# decompile_luajit

批量反编译 LuaJIT 字节码文件的命令行工具（Windows / Linux 均可运行）。

本工具本身**不解析** LuaJIT 字节码，底层反编译完全由外部程序
[`luajit-decompiler-v2`] 完成。`decompile_luajit` 只负责：

- 在 `PATH` 中定位 `luajit-decompiler-v2`；
- 递归扫描输入目录中的 `.lua` 文件（不区分大小写）；
- 逐个探测 `.lua` 是 LuaJIT 字节码还是普通 Lua 源码：
  - 字节码交给反编译器（`INPUT -o <临时目录> -s`），通过临时目录提交结果；
  - 源码不反编译，直接逐字节复制到对应输出位置；
- 按相对路径镜像输出目录结构；
- 统计 Success / Failed / Skipped 并输出最终报告与退出码。

[`luajit-decompiler-v2`]: https://github.com/mlyoshi/luajit-decompiler

## 编译与安装

要求：Rust 工具链（rustc / cargo，edition 2024，即 Rust 1.85+）。

```powershell
# 开发构建
cargo build

# 发布构建（产物：target/release/decompile_luajit[.exe]）
cargo build --release
```

质量检查（本仓库交付前全部通过）：

```powershell
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build --release
```

安装到 `~/.cargo/bin`（或 `%USERPROFILE%\.cargo\bin`）：

```powershell
cargo install --path .
```

## 外部依赖：luajit-decompiler-v2

本工具**硬依赖** `luajit-decompiler-v2`，不会回退到其他反编译器，也没有
自定义反编译器路径参数。

1. 安装 `luajit-decompiler-v2`，确保可执行文件名为：
   - Windows：`luajit-decompiler-v2.exe`（也兼容 `.bat` / `.cmd` 等 `PATHEXT` 扩展名）
   - Linux / macOS：`luajit-decompiler-v2`（需要可执行权限，`chmod +x`）
2. 把该可执行文件所在目录加入 `PATH`：
   - Windows（PowerShell，用户级永久生效）：

     ```powershell
     [Environment]::SetEnvironmentVariable(
         "Path", [Environment]::GetEnvironmentVariable("Path", "User") + ";C:\tools\bin", "User")
     ```

     或临时会话：`$env:PATH = "C:\tools\bin;$env:PATH"`

   - Linux / macOS：

     ```sh
     export PATH="/opt/luajit-decompiler/bin:$PATH"   # 写入 ~/.bashrc 或 ~/.zshrc
     ```

3. 验证：

   ```powershell
   Get-Command luajit-decompiler-v2    # Windows
   which luajit-decompiler-v2          # Linux/macOS
   ```

程序启动后会首先检查 `PATH`（Windows 会按 `PATHEXT` 依次尝试
`.COM/.EXE/.BAT/.CMD` 等扩展名）。找不到时立刻退出并打印：

```text
Error: luajit-decompiler-v2 was not found in PATH.

Please install luajit-decompiler-v2 and ensure it is available in PATH.
```

## CLI 用法

```text
decompile_luajit <INPUT_DIR> <OUTPUT_DIR> [OPTIONS]
```

### 参数说明

| 参数 | 说明 |
| --- | --- |
| `INPUT_DIR` | 必填，待扫描的输入目录（必须存在且是目录） |
| `OUTPUT_DIR` | 必填，反编译结果输出目录（不存在会自动创建） |
| `-f`, `--force` | 覆盖已经存在的输出文件；缺省时已有文件被跳过（Skipped） |
| `-v`, `--verbose` | 打印每个文件的执行命令行、状态和错误详情、反编译器完整路径 |
| `-q`, `--quiet` | 只输出必要错误与最终统计，不打印逐文件过程（与 `--verbose` 互斥） |
| `-h`, `--help` | 显示帮助（不需要目录参数） |
| `-V`, `--version` | 显示版本（不需要目录参数） |

### 行为要点

- 递归扫描 `INPUT_DIR` 下所有普通文件，只处理扩展名 `.lua`（大小写不敏感）；
- 不跟随目录符号链接，避免循环扫描；扫描错误单独以 `warning:` 报告，不会伪装成反编译失败；
- 按相对路径排序处理，每次执行顺序稳定；
- 输出完整保留相对目录结构（不同目录下的同名 `Client.lua` 不会互相覆盖）；
- 若 `OUTPUT_DIR` 位于 `INPUT_DIR` 内部，整个输出目录会被排除，不会把结果再次当输入；
- 输入目录与输出目录相同会被直接拒绝；
- 每个文件都会先读取开头几 KB 判断类型：
  - 以 `ESC 'L' 'J'`（`1B 4C 4A`）开头的是 LuaJIT 字节码，调用反编译器；
  - 其余不含 NUL 字节的内容视为 Lua 源码（兼容 UTF-8 BOM、GBK/ANSI 编码），直接复制，不调用反编译器，逐文件状态显示为 `COPIED`；
  - 其余二进制内容（例如标准 Lua 5.1 字节码）无法安全处理，记为 Failed 并给出原因，**不会**被复制成 `.lua`；
- 输出目录按需创建：失败文件不会留下空目录（只会删除本次运行中为它新建的空目录，已存在或包含其他结果的目录不受影响）；源目录中本身不含 `.lua` 的目录不会出现在输出中；
- 反编译器从不直接写正式输出：先在目标目录中创建唯一临时目录
  `目标文件.<pid>.tmp/`，以 `INPUT -o 临时目录 -s` 调用（`luajit-decompiler-v2`
  的 `-o` 是**输出目录**，会写入 `临时目录/<输入文件名>`）；退出码为 0 且临时目录中
  存在产物才重命名为正式输出；失败时删除临时目录（清理失败会记入失败详情），
  **不会**留下伪装成成功结果的 `.lua` 文件；源码复制同样先写唯一临时文件
  `目标文件.<pid>.tmp`，成功后才重命名为正式文件；
- 单个文件失败不会中断批处理，所有文件处理完后一定输出统计；
- 串行处理（第一版不引入并行），输出稳定、便于排错。

## 使用示例

```powershell
# 基本用法
decompile_luajit .\assets .\decompiled

# 覆盖已有输出
decompile_luajit .\assets .\decompiled --force

# 查看每个文件的执行命令与错误详情
decompile_luajit .\assets .\decompiled --verbose

# 只看最终统计
decompile_luajit .\assets .\decompiled --quiet
```

普通模式输出（节选）：

```text
LuaJIT Batch Decompiler
=======================

Input directory : .\assets
Output directory: .\decompiled
Decompiler       : luajit-decompiler-v2

Found 125 Lua files.

Processing...
[1/125] OK      legacy/luadev/src/dev/app/market/Client.lua
[2/125] OK      legacy/luadev/src/dev/app/fishing/World.lua
[3/125] FAILED  legacy/luadev/src/dev/app/fishing/Sales.lua
[4/125] SKIPPED legacy/luadev/src/dev/app/fishing/Rhythm.lua
[5/125] COPIED  legacy/luadev/src/dev/app/fishing/Util.lua

=======================
Summary
=======================
Total   : 125
Success : 118
Copied  : 12
Failed  : 4
Skipped : 3

Failed files:
  legacy/luadev/src/dev/app/fishing/Sales.lua
    decompiler exited with code 1
    stderr: <反编译器的 stderr 内容>

Completed.
```

## 统计与退出码

处理状态分三类，恒有 `Total = Success + Failed + Skipped`：

| 状态 | 含义 |
| --- | --- |
| Success | 反编译成功并已提交正式输出文件；普通 Lua 源码的复制也算 Success |
| Failed | 源码读取/探测失败、无法识别的二进制 `.lua`、目录创建失败、进程启动失败、退出码非 0、输出文件缺失、最终提交失败等 |
| Skipped | 目标文件已存在且未指定 `--force` |

`Copied` 是 `Success` 的子集，表示该文件是普通 Lua 源码、未经反编译直接复制；
逐文件状态显示为 `COPIED`。统计块恒有 `Total = Success + Failed + Skipped`，
且 `Copied <= Success`。被跳过（Skipped）的文件不会计入 `Copied`。

退出码：

| 退出码 | 含义 |
| --- | --- |
| 0 | 所有文件均 Success 或 Skipped，且扫描阶段没有错误 |
| 1 | 存在 Failed 文件，或扫描阶段出现错误（致命错误同样为 1，错误打印到 stderr） |
| 2 | 命令行参数错误（clap），例如缺少必填目录或 `--quiet --verbose` 同时使用 |

`Failed files:` 一节会为每个失败文件给出相对路径与失败原因（含反编译器 stderr）。
`--quiet` 模式下只输出最终统计块。
