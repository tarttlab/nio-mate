# NIO Mate Lab · 懒猫微服

供 x86_64 微服本地安装。首次启动需要拉取 debian:trixie-slim。LPK 内含本分支的 nio-mated、网页、许可证与源码。应用 ID 为 com.tarttlab.niomate，入口为 nio-mate-lab。独立安装，不会自动迁移原版数据。仅授权车主访问，不要开启公开路径。多位获授权的用户会看到同一份车辆数据。

通过懒猫客户端本地安装 LPK，打开后登录蔚来账号。需要 Telegram 时填写自己的 Bot 和 Chat ID，按车检查事件开关。旧版定时播报默认关闭。若同时运行旧实例，请避免重复轮询、重复推送及共用长轮询 Bot。

数据库和密钥分别保存在 /lzcapp/var/data 和 /lzcapp/var/keys。卸载前导出备份，妥善保管密钥。切换回旧版时先停用本应用，不要直接覆盖旧数据库。

## 从源码构建

在 Debian 13 amd64 的干净 Git 检出中使用 Rust stable、Node.js 22、npm 和 lzc-cli 2.0.9。仓库根目录执行以下命令。

```sh
sh deploy/lazycat/build.sh
sh deploy/lazycat/smoke.sh deploy/lazycat/dist/nio-mate-tarttlab-2.7.1-amd64.lpk
```

冒烟测试会临时启动本地服务，使用空目录和 27861 端口，仅在可信隔离环境中运行。测试覆盖健康接口和网页资源。懒猫登录、容器启动、真实车辆、Telegram 和 MQTT 仍需设备联调。
