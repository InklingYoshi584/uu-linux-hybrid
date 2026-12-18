export type Step = { name: string; outcome: string; detail: string; elapsed_ms?: number; count?: number }
export type Check = Step & { key: string; steps: Step[]; checked_at?: number }
export type OperationRecord = {
  id: number; timestamp: number; category: string; name: string; outcome: string
  summary: string; elapsed_ms?: number; steps: Step[]
}
export const labels: Record<string, string> = {
  failed: '失败', passed: '通过', running: '运行中', skipped: '跳过', unchecked: '未检测',
}
export const time = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'short', timeStyle: 'medium', hour12: false })
export function duration(ms?: number) {
  return ms == null ? '—' : ms < 1000 ? ms + ' ms' : (ms / 1000).toFixed(2) + ' s'
}

// Only names/categories defined by the backend are static. Free text can include
// local paths, user input and network addresses, so never copy it verbatim.
function line(row: Step | OperationRecord) {
  const text = 'detail' in row ? row.detail : row.summary
  const code = text?.match(/(?:错误码|返回码|启动返回|os error|HTTP|curl)\s*[：:]?\s*(-?\d{1,5})(?![\d.])/i)
  const repeated = 'count' in row && row.count && row.count > 1 ? ' ×' + row.count : ''
  return '[' + labels[row.outcome] + '] ' + row.name + repeated + '  ' + duration(row.elapsed_ms) + (code ? '  ' + code[0] : '')
}
export function formatRecord(row: Check | OperationRecord) {
  const prefix = 'timestamp' in row ? time.format(row.timestamp) + ' ' + row.category + ' ' : ''
  return [prefix + line(row), ...row.steps.map(step => '  + ' + line(step))].join('\n')
}
