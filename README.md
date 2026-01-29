# Orchids2CC

Rust TUI 代理服务器，将 orchids.app 的模型服务代理出来供 Claude Code 使用。

## 功能

- TUI 界面配置代理服务器
- 支持 Anthropic Messages API (`/v1/messages`)
- 支持 SSE 流式响应
- 请求统计和日志显示

## 安装

```bash
cargo build --release
```

## 使用方法

### TUI 模式
```bash
./target/release/orchids2cc
```

在 TUI 界面中：
- `↑↓` 或 `j/k`: 选择配置项
- `Enter` 或 `e`: 编辑配置
- `s`: 启动服务器
- `q`: 退出

### 推荐模式：浏览器托管模式 (无需手动获取 Token)

这是最简单、最稳定的使用方式。程序会自动管理浏览器会话，自动提取 Token 和 Project ID，并保持 Token 持续更新。

```bash
./target/release/orchids2cc --browser
```

**首次运行：**
1. 程序会打开 Chrome 浏览器窗口。
2. 请在窗口中登录 orchids.app。
3. 登录成功后，程序会自动开始服务。

**再次运行：**
由于程序会保存浏览器数据，下次运行时通常无需再次登录，服务会立即启动。建议保持 Chrome 窗口开启（可最小化），以便持续刷新 Token。

### 传统模式 (无头模式)

如果你在远程服务器上运行，无法使用浏览器，可以使用无头模式：

```bash
ORCHIDS_USER_ID=user_... \
ORCHIDS_PROJECT_ID=project_... \
ORCHIDS_TOKEN=sess_... \
./target/release/orchids2cc --headless
```

### 如何获取配置信息 (仅传统模式需要)

如果自动浏览器模式无法工作，你可以手动获取这些信息：

1. 在浏览器中打开并登录 [orchids.app](https://orchids.app)
2. 打开开发者工具 (F12 或右键 -> 检查)
3. 切换到 "Console" (控制台) 标签页
4. 粘贴并运行以下代码：

```javascript
// 获取 User ID
(function() {
    // 优先尝试 project-storage
    const projectStorage = localStorage.getItem('project-storage');
    if (projectStorage) {
        try {
            const data = JSON.parse(projectStorage);
            const uid = data.userId || data.state?.userId;
            if (uid) return uid;
        } catch(e) {}
    }

    // 备用方案：遍历查找
    const keys = Object.keys(localStorage);
    for (const key of keys) {
        if (key.includes('user') || key.includes('clerk')) {
            try {
                const value = localStorage.getItem(key);
                const parsed = JSON.parse(value);
                if (parsed.id) return parsed.id;
            } catch(e) {}
        }
    }
    return "Not found";
})()
```

5. 复制输出的 ID (通常以 `user_` 开头) 并设置为 `ORCHIDS_USER_ID`
6. 同样可以通过以下代码获取 `projectId`：

```javascript
// 获取 Project ID
(function() {
    const projectStorage = localStorage.getItem('project-storage');
    if (projectStorage) {
        try {
            const data = JSON.parse(projectStorage);
            const pid = data.currentProject?.id || data.state?.currentProject?.id;
            if (pid) return pid;
        } catch(e) {}
    }
    return "Not found";
})()
```

### 获取 Token (ORCHIDS_TOKEN)

Orchids API 需要 session token 才能访问，**不能使用 Anthropic API Key (sk-...)**。

1. 在开发者工具中切换到 **Application** (应用) 标签页
2. 左侧展开 **Cookies** -> `https://orchids.app`
3. 找到名为 `__session` 的 Cookie
4. 复制它的值（很长的一串字符），这就是 `ORCHIDS_TOKEN`

或者在 Console 中运行：

```javascript
// 获取 Token
(function() {
    const match = document.cookie.match(/__session=([^;]+)/);
    return match ? match[1] : "Not found (please check Application -> Cookies)";
})()
```
