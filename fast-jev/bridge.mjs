// fast-jev-compaction-codex ed43d27b4f937ea76ea35ba963eca5cb98fc8307
import { compact, JevClient, collectToolCalls } from './dist/index.js'
import { readFileSync } from 'node:fs'
import { execFileSync } from 'node:child_process'

async function main() {
  const messages = []
  const pairs = new Map()
  for (const row of JSON.parse(readFileSync(0, 'utf8'))) {
    const m = {role:row.role, text:row.text ?? '', toolUses:[]}
    if (row.tool) {
      let input
      try { input = JSON.parse(row.input) } catch { input = {input:row.input} }
      m.toolUses.push({tool_use_id:row.id,tool:row.tool,input})
      pairs.set(row.id, row.index)
    } else if (row.id) {
      m.toolResults = [{tool_use_id:row.id,text:row.result,isError:row.error}]
    }
    messages.push(m)
  }
  const calls = collectToolCalls(messages, 6)
  if (!calls.some(c => !c.pinned)) return []
  const apiKey = process.env.TYPESAFE_API_KEY ||
    execFileSync('/usr/bin/secret-tool', ['lookup','application','codex-jev','provider','typesafe'],{encoding:'utf8'}).trim()
  const client = new JevClient({provider:'typesafe',apiKey})
  const {decisions} = await compact(messages, client)
  return decisions.flatMap((d,i) => {
    if (d.id !== calls[i].id) throw Error('decision mismatch')
    return d.action === 'keep' ? [] : [[pairs.get(calls[i].tool_use_id),d.action]]
  })
}
main().then(plan => process.stdout.write(JSON.stringify(plan))).catch(() => {process.exitCode=1})
