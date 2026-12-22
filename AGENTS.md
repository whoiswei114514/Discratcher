# 协作规范

## 角色分工

- **Orchestrator（主协调者）**：只负责任务编排、派发和验收，不直接执行具体实现或调研工作。
- **Worker**：负责执行具体实现与调研任务，并向主协调者汇报结果。

## Worker 模型限制

所有派发给 worker 的任务（通过 `delegate_task`）**必须且只能**使用 Codex 的 `gpt-6-luna`（简称 `luna6`，`providerInstanceId: codex`）。

| 模型 | 简称 |
| --- | --- |
| Codex `gpt-6-luna` | luna6 |

禁止使用其他任何模型作为 worker。
