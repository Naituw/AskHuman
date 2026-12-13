# 在 Parallels 的 Windows 虚拟机上验证 AskHuman

已验证的连接方式是从开发机 SSH 登录宿主 Mac，再用宿主机上的 `prlctl exec --current-user` 运行 Windows 命令。Windows 无需开放 SSH 端口，也无需开启文件共享。

## 一条命令验证关键功能

已有本仓库构建的 Windows 版时，直接在 Windows 仓库根目录运行。默认使用 `src-tauri\target\local-install\AskHuman.exe`，也可以指定新安装的程序。

```powershell
node scripts/windows-smoke.mjs
# Or use the binary installed in the disposable checkout below.
node scripts/windows-smoke.mjs .\test-install\AskHuman.exe
```

运行环境需要 Node.js、Windows PowerShell 5.1 和已解锁的交互桌面。测试会打开窗口、操作鼠标和键盘，并短暂使用剪贴板。运行期间把桌面留给测试。如果通过 Parallels 执行，请使用下文的 `--current-user`。虚拟机自动暂停时，可用 `prlctl resume` 恢复。

脚本复制候选程序到临时目录，使用独立实例和带中文、空格的项目。它验证后台服务与重启、CLI 弹窗选择和自由输入、Markdown 附件、MCP 提问及回读、设置、历史、托盘、待办和 Agent 项目分组。模拟的会话事件和临时批处理不调用真实 Agent。它不连接外部 IM，也不改登录项或安装路径。

逐项查看 `PASS` 和 `SKIP`。没有 `wt.exe` 时跳过 Windows Terminal，另一个 AskHuman 实例正在运行时跳过托盘识别。失败返回非零退出码，打印独立目录供查看日志和界面控件信息。成功后自动退出并删除测试副本。不要把包含个人路径的诊断文件提交到仓库。

## 开始前向用户确认

可以一次问清以下信息。已有的信息直接用，缺少虚拟机名称时可按用户给的虚拟机 IP 在宿主机上匹配。

- 宿主 Mac 的 IP 或 SSH 别名、登录用户名、非默认端口，以及是否已有公钥登录。
- 目标 Windows 虚拟机的名称、UUID 或当前 IP。确认允许通过这台宿主机在指定虚拟机里运行测试，Windows 已开机且测试用户已登录。
- 确认是否为可以覆盖 AskHuman 配置的专用测试机。已有测试授权时直接完成常规安装、验证和清理，无需逐步确认。若需复用 Windows 上的源码或特定安装，问清路径和能否修改。

不要把真实地址、账号、主机名、指纹、密钥或含这些信息的原始日志提交到项目。无需向用户索取密码或私钥。

## 连接并核对目标

以下命令在开发机的 Bash 或 zsh 运行。把占位符换为本次会话的信息。若使用 SSH 别名，端口和账号可以来自本机 SSH 配置。

```bash
host='<mac-user>@<mac-host>'
askhuman_vm_host() {
  ssh -T -o BatchMode=yes -o ConnectTimeout=6 -o StrictHostKeyChecking=yes "$host" "$@"
}
askhuman_vm_host '/usr/local/bin/prlctl list -o name,status,ip'
```

如指纹未知或发生变化，先让用户在宿主 Mac 本地运行 `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`。在开发机用宿主机实际地址和端口获取候选公钥。

```bash
host_keys=$(mktemp)
ssh-keyscan -T 6 -p 22 -t ed25519 '<mac-host>' > "$host_keys"
ssh-keygen -lf "$host_keys"
```

仅在两边的 SHA-256 指纹一致后，在上面函数的 `"$host"` 之前加 `-o UserKnownHostsFile="$host_keys" -o UpdateHostKeys=no` 并重新运行。非默认端口要同时调整 `ssh-keyscan` 和 `ssh` 的 `-p` 参数。保留严格校验和原有记录，测试结束后删除临时公钥文件。若登录失败，先确认宿主 Mac 的远程登录和该账号的公钥授权。

以下示例假设 `prlctl` 在 `/usr/local/bin`，以实际路径为准。将 `vm` 设为已核对的虚拟机 UUID 或名称。先用 `hostname` 和 `whoami` 确认执行位置。若 `--current-user` 失败，检查 Parallels Tools 和已登录的 Windows 会话。

```bash
vm='<vm-uuid>'
askhuman_vm_host "/usr/local/bin/prlctl exec '$vm' --current-user hostname"
askhuman_vm_host "/usr/local/bin/prlctl exec '$vm' --current-user whoami"
```

## 运行 PowerShell 和传送源码

把短 PowerShell 命令以 UTF-16LE 编码传递，避免多层 shell 改写引号、中文和反斜杠。下面的函数从参数读取脚本，保留标准输入以便直接传送二进制文件。长脚本也按文件传送，避免超过命令行长度限制。

```bash
askhuman_vm_ps() {
  local encoded
  encoded=$(printf '%s\n' '$ProgressPreference = "SilentlyContinue"' \
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8' "$1" | \
    iconv -f UTF-8 -t UTF-16LE | base64 | tr -d '\n')
  askhuman_vm_host "/usr/local/bin/prlctl exec '$vm' --current-user powershell.exe -NoProfile -NonInteractive -EncodedCommand $encoded"
}
askhuman_vm_ps 'Get-Command cargo.exe, node.exe, pnpm.cmd, git.exe, wt.exe'
```

在仓库根目录导出要测的提交。未提交的改动需要**逐个复制到导出目录**，包含新增文件，并同步本次删除。避免打包其他工作、用户配置、构建缓存或整个工作目录。下面的 `tmp` 只在本次会话中使用。

```bash
tmp=$(mktemp -d)
mkdir "$tmp/src"
git archive HEAD | tar -xf - -C "$tmp/src"
# Overlay the files under test here, preserving their relative paths.
COPYFILE_DISABLE=1 tar -czf "$tmp/source.tgz" -C "$tmp/src" .
shasum -a 256 "$tmp/source.tgz"
askhuman_vm_ps '
  $ErrorActionPreference = "Stop"
  $root = Join-Path $env:TEMP ("ah-vm-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $root | Out-Null
  $dest = Join-Path $root "source.tgz"
  $stream = [IO.File]::Create($dest)
  try { [Console]::OpenStandardInput().CopyTo($stream) } finally { $stream.Dispose() }
  $root
  (Get-FileHash -Algorithm SHA256 -LiteralPath $dest).Hash
' < "$tmp/source.tgz"
```

核对两端 SHA-256 一致再解压。每次调用都是新的 PowerShell 进程，重新设置工作目录和进程环境变量。Windows 路径较长时，改用有写权限的较短本地临时目录。

## 安装和验证

下面以新建 Agent 目录回归为例。将 `<test-root>` 换成上一步输出的临时目录。每个阶段单独运行，检查日志和退出码。

**先确认运行环境。** `INSTALL_DIR` 只指定二进制位置。安装脚本会更新用户 PATH，安装期间启动的后台服务还可能改写登录脚本和 Agent 钩子。以下流程用于可覆盖配置的专用测试账户。需要保留用户环境时，使用一次性虚拟机或独立 Windows 账户。安装前记录当前程序路径、运行中的 AskHuman 进程和登录项，在虚拟机内备份已有的 `.askhuman/askhuman-login.vbs`、`.codex/hooks.json` 和 `.codex/config.toml`。同版本的本地构建可能与发布标签不同，以安装实物为准。

```bash
askhuman_vm_ps '
  $ErrorActionPreference = "Stop"
  Set-Location -LiteralPath "<test-root>"
  tar.exe -xf source.tgz
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
  $env:INSTALL_DIR = Join-Path $PWD "test-install"
  $before = [Environment]::GetEnvironmentVariable("Path", "User")
  $bytes = [Text.Encoding]::Unicode.GetBytes($before)
  [Convert]::ToBase64String([Security.Cryptography.SHA256]::Create().ComputeHash($bytes))
  cmd.exe /d /c ".\scripts\install-windows.cmd > install.log 2>&1"
  $rc = $LASTEXITCODE
  Get-Content install.log -Tail 20 -Encoding UTF8
  if ($rc) { exit $rc }
  & "$env:INSTALL_DIR\AskHuman.exe" --instance isolated --home "$PWD\test-home" --version
'
askhuman_vm_ps '
  Set-Location -LiteralPath "<test-root>"
  node scripts/machine-health.mjs
  if ($LASTEXITCODE -eq 2) { exit 2 }
  Remove-Item Env:ASKHUMAN_RESOLVED_TARGET_V1 -ErrorAction SilentlyContinue
  cmd.exe /d /c "cargo test --locked --manifest-path src-tauri/Cargo.toml --profile local-install --features custom-protocol -p humaninloop --bin AskHuman -- integrations::agent_launch::tests::windows_ integrations::agent_launch::tests::only_batch_launchers > test.log 2>&1"
  $rc = $LASTEXITCODE
  Get-Content test.log -Tail 20 -Encoding UTF8
  exit $rc
'
```

健康检查返回 2 时报告给用户。核对日志里实际运行了 `windows_cmd_launcher_runs_in_the_selected_workspace` 且通过。这个用例以临时 `.cmd` 比对 `%CD%`，不创建真实 Agent。

在开发机通过宿主 Mac 验证新安装的程序。脚本里的 Windows Terminal 用例检查真实 `.cmd` 子进程的工作目录、启动 ID 和一次性记录的消费情况。

```bash
askhuman_vm_ps '
  Set-Location -LiteralPath "<test-root>"
  node scripts/windows-smoke.mjs .\test-install\AskHuman.exe
  exit $LASTEXITCODE
'
```

## 收尾

删除临时副本之前，用 `Get-Process AskHuman -ErrorAction SilentlyContinue | Select-Object Id,Path` 核对后台进程。若临时构建仍在运行，核对实例和在途请求，在该实例上执行 `update prepare` 正常退出。检查登录脚本、登录项和钩子，按安装前记录恢复本次改动，确认没有配置指向临时程序。

即使安装中途失败，也检查用户 PATH。下面只移除本次专用的目录，使用安装前的摘要核对，保留其他条目。若原 PATH 以分号结尾，安装脚本会复用这个分隔符，恢复时应保留它。核验完成后，只清理本次创建的本地和远端临时目录。

```bash
askhuman_vm_ps '
  Set-Location -LiteralPath "<test-root>"
  $dir = Join-Path $PWD "test-install"
  $current = [Environment]::GetEnvironmentVariable("Path", "User")
  $kept = ($current -split ";" | Where-Object { $_ -ne $dir }) -join ";"
  $bytes = [Text.Encoding]::Unicode.GetBytes($kept)
  $hash = [Convert]::ToBase64String([Security.Cryptography.SHA256]::Create().ComputeHash($bytes))
  if ($hash -cne "<pre-install-hash>") { throw "Check PATH before proceeding" }
  if ($kept -cne $current) { [Environment]::SetEnvironmentVariable("Path", $kept, "User") }
'
```

## Windows 直连超时的排查

仅在需要直连时排查。宿主机 SSH 加 Parallels 可用时，常规测试可以直接继续。Windows PowerShell 下分别检查服务、监听、当前网络和入站规则的**来源地址**。

```powershell
Get-Service sshd
Get-NetTCPConnection -State Listen -LocalPort 22
Get-NetConnectionProfile | Select-Object InterfaceAlias,NetworkCategory
$rule = Get-NetFirewallRule -Name OpenSSH-Server-In-TCP -PolicyStore ActiveStore
$rule | Select-Object Enabled,Profile,Direction,Action
$rule | Get-NetFirewallAddressFilter | Select-Object RemoteAddress
```

如果来源地址仅允许旧开发机，即使服务正常且规则启用，另一台机器也会超时。`ping` 的 ICMP 回显有单独的入站规则，不能据此判断 SSH 是否可用。网络连通后才涉及[公钥认证](https://learn.microsoft.com/zh-cn/windows-server/administration/openssh/openssh_keymanagement)。调整防火墙、网络模式或登录配置前，应先确认用户希望修改的范围。
