// Which failures offer 反馈问题. The default is yes: only what is known to be put right by
// the user is held back, so wording that changes costs a spare button, never a lost report.
// The help menu can always open the form.
import { t } from './i18n'

/** The interface's own messages about something the user can put right. */
const OWN = [
  'drive.none', 'drive.busy', 'drive.probing', 'drive.unsupported',
  'cal.hintNoDisc', 'cal.checking', 'cal.notCalDisc', 'cal.unreadable',
  'process.discChanged', 'process.familyMismatch', 'process.driveChanged', 'process.discReplaced',
  'burn.midDeclined',
  'holo.spinNoModels', 'holo.framesTooMany', 'holo.sizeMismatch', 'holo.previewEmpty',
  'video.spin', 'video.unreadable', 'depth.gone', 'import.notNumber',
  'models.offline', 'models.gone', 'settings.localeInvalid', 'wizard.saveFailed',
]

/** IMAPI2 codes for the disc or the drive's state (see `imapi_explanation` in disc-core): no
 *  disc, wrong or upside down disc, not ready, formatting, busy, write protected, speed
 *  mismatch, locked, not blank, unsupported, not erasable. 0402 is not here: the app found
 *  that disc burnable and Windows did not. */
const IMAPI = /0x(?:C0AA020[2-7]|C0AA0209|C0AA020F|C0AA0210|C0AA040[56]|C0AA0909|80AA0904)\b/i

/** Sense codes for the same: no disc, not ready, unsupported disc, and a disc that cannot be
 *  read, written or calibrated on (medium error). Hardware errors and refused commands stay. */
const SENSE = /sense (?:0?2\/|0?3\/|[0-9A-F]{1,2}\/(?:30|3A|73)\/)/i

/** disc-core's own words, which reach the page in Chinese whatever the language. */
const CORE = [
  // The disc and the drive.
  '光驱里没有', '光驱中没有光盘', '没有选择光驱', '目前只支持 DVD 和 CD', '这张盘已经刻过', '系统正在读取这张光盘',
  '光驱里的光盘已更换', '光驱没有弹出', '无法使用光驱，可能正被其他程序占用', '需要以管理员身份运行', 'dvd+rw-tools',
  'Linux 暂不支持刻录 CD', '不是校准盘', '请清洁盘面', '且无法切换为恒定转速',
  // Files, folders and names.
  '磁盘空间不足', '找不到文件', '单个文件不能超过', '文件大小已变化', '视频超过 1 GB', '所选文件夹', '这个文件夹不是设计',
  '不是设计文件夹', '名称不能为空', '名称含有不能使用的字符', '名称太长', '同名', '该名称已被',
  // What a design or a calibration file holds.
  '不支持的 3D 模型格式', '没有找到有效三角形', '不是有效的 GLB 文件', '场景中没有可见模型', '投稿包有',
  '文件中没有', '参数不完整', '请检查参数', '请检查半径', '装不下所选文件', '尚未安装深度模型',
  // The network.
  '无法连接模板库', '深度模型下载失败',
]

/** Whether `message` reads as the text under `key`, whatever its blanks were filled with. */
function says(message: string, key: string) {
  let at = 0
  for (const part of t(key).split(/\{\w+\}/)) {
    const found = message.indexOf(part, at)
    if (found < 0) return false
    at = found + part.length
  }
  return true
}

export function reportable(message: string): boolean {
  if (/GitHub|Issues/.test(message)) return true
  return !(
    IMAPI.test(message) ||
    SENSE.test(message) ||
    CORE.some((words) => message.includes(words)) ||
    OWN.some((key) => says(message, key))
  )
}
