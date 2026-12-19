# 原生软件包发布

## 发布到 GitHub

在 GitHub 的 Actions 中选择 **Release native packages → Run workflow → main**。不需要预先创建标签或配置 AUR 密钥。普通 push 不触发原生发布，GHCR 仍按自己的工作流更新。

工作流按上海日期查找当日最大标签序号再加一，例如 `v20261219.2`。同一时间只运行一个发布任务。两个构建任务使用同一提交，只有最后的发布任务有仓库写权限。先上传草稿，重新下载比对摘要，通过后公开发布。

| 文件 | 用途 |
| --- | --- |
| `uu-linux-hybrid_版本-1_amd64.deb` | Debian 13 安装包 |
| `uu-linux-hybrid-版本-arch-x86_64.tar.gz` | Arch 专用预编译文件，供 AUR 的 -bin 使用 |
| `SHA256SUMS` | 两份文件的校验值 |

GitHub 另提供标签源码。已发布版本不覆盖、不清理，旧 AUR 配方仍可能引用它们。构建失败可重跑。脚本发现同名标签或草稿时会停止；已有正式标签时重新触发工作流计算新版本。发布阶段若留下草稿，先检查标签、目标提交和附件，确认是本次未发布的草稿后再处理，脚本不会自动覆盖它。

## 在自己的 Arch PC 发布 AUR

使用配置好 AUR SSH 和 Git 身份的普通用户。需要 base-devel、git、curl 和 GitHub CLI。首次发布先确认包名可用，检查 SSH 身份和两个仓库权限。检出拟发布标签，在仓库根目录运行以下任一命令。

```sh
scripts/publish-aur
scripts/publish-aur v20261219.1
```

默认通过已登录的 gh 查询最新正式版，也可以直接指定标签。可以跳过中间版本。脚本核对二进制 SHA-256 和标签中的打包模板，只执行本地模板。源码包的校验值由 GitHub 提供的实际标签归档计算。核对两个仓库的 diff 后输入 y，各提交一次。已是同版本时跳过，遇到降级则退出。第二个仓库推送失败时，修复原因后用同一标签重跑。

## 本地复核

在 Linux x86_64 仓库根目录使用 Docker，从 HEAD 归档构建。未提交的源码不进入容器。两次调用之间不要切换提交。产物在 `target/native/`，相同版本的本地文件会被替换。以下命令需要联网，不会发布。

```sh
version=$(scripts/native-version)
scripts/build-native arch "$version"
scripts/build-native deb "$version"
actionlint .github/workflows/native.yml
```

Arch 在普通用户下运行 makepkg，比较源码包与二进制包的安装内容。Debian 使用 Node 24 和 Rust 的 trixie 镜像构建，在干净的 Debian 13 中启用 i386 并验证安装和 purge。实际 systemd 与网络验收另见[验证与交接](verification.md)。
