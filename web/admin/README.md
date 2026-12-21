# 后台管理前端

内部运营和风控使用的 React + TypeScript + Vite 单页应用。页面包括登录、转账审核队列（查看详情/风险决策/执行步骤，并可直接从详情弹窗批准/拒绝；确认弹窗会再次展示金额、用户、钱包与风险原因）、转账记录（按状态和用户 ID 筛选历史转账并查看详情）、用户角色管理（邮箱搜索、按角色筛选、查看用户 ID、跳转到该用户的审计记录、授予/撤销 `admin` / `reviewer`，清空角色前提示）和审计日志（按来源查看用户角色变更与转账审核记录，支持动作、日期范围筛选与 URL 预置 `source` / `query` / `action` / `from` / `to` 筛选）。页面通过同源 `/api` 调用 `services/admin`。

## 视觉与交互

后台采用 Editorial Sidebar 风格：暖纸色侧栏、半调网点背景、`Micro Pay` 衬线字标、等宽数字与时间戳、单一森林绿数据强调色，以及白色细描边卡片。侧栏包含角色感知的主导航、页面搜索（`⌘K` / `Ctrl+K`）、会话状态卡、当前视图卡和用户行；桌面端可折叠为图标栏，小屏自动切换为顶部导航。

视觉令牌与响应式规则集中在 `src/styles.css`；侧栏结构与品牌组件位于 `src/components/AppShell.tsx`、`BrandMark.tsx`、`EditorialAvatar.tsx`、`SidebarIcon.tsx`。所有导航链接保留可访问名称与 `aria-current`，折叠按钮提供 `aria-expanded`，交互元素均有键盘焦点样式。

## 开发

```bash
npm ci
npm run dev
```

开发服务器默认监听 `http://localhost:5173`，并将 `/api` 代理到 `http://127.0.0.1:8090`。本地启动后有角色账号即可登录；首个管理员可用：

```bash
cargo run -p auth -- --set-roles admin@example.com admin
```

## 检查与构建

```bash
npm run typecheck
npm run test
npm run build
```

生产构建输出到 `dist/`；由 `services/admin` 通过 `ADMIN_WEB_DIR`（默认 `web/admin/dist`）同源托管，并对非 `/api` 的 GET 路由回退到 `index.html`。部署前需先执行 `npm ci && npm run build`，并确认浏览器访问的来源与 `ADMIN_PUBLIC_ORIGIN` 一致。

## 结构

- `src/api.ts`、`src/types.ts`：同源请求、CSRF 头、401 单次刷新重试、403 刷新会话并通知界面权限变化、跨标签页刷新锁、统一错误模型。浏览器不支持 Web Locks 时，刷新锁退化为页面内 single-flight；多标签页同时刷新仍可能触发 refresh token 复用保护并需要重新登录。
- `src/App.tsx`：会话加载、路由和按角色导航。
- `src/format.ts`：金额、时间、转账状态、风险决策和执行步骤的展示转换。
- `src/components/AppShell.tsx`、`BrandMark.tsx`、`EditorialAvatar.tsx`、`SidebarIcon.tsx`：Editorial Sidebar 外壳、品牌标记、手绘头像与内联 SVG 图标。
- `src/components/Modal.tsx`、`TransferDetailModal.tsx`：弹窗（Escape 关闭）和可复用的转账详情弹窗。
- `src/styles.css`：暖纸主题、排版、数据表、弹窗与响应式布局令牌。
- `src/pages/Login.tsx`、`Reviews.tsx`、`Transfers.tsx`、`Users.tsx`、`Audit.tsx`：登录、转账审核（含详情与审核动作）、转账记录（状态/用户筛选与只读详情）、用户角色（含审计跳转）、审计日志（含 URL 预置筛选）页面。
- `src/*.test.ts(x)`、`src/pages/*.test.tsx`：API 客户端、会话外壳和页面交互测试。
