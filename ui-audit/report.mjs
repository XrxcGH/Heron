/** One readable report: the same finding in many looks or states is one entry. */
export function report({ findings, excused, visited, looks, seconds }) {
  const groups = Map.groupBy(findings, (f) => [f.rule, f.where, f.detail.replace(/[\d.]+/g, '#')].join('|'));
  const rules = Map.groupBy(groups.values(), (group) => group[0].rule);
  const lines = [
    `UI audit: ${groups.size ? `${groups.size} problems in ${rules.size} rules` : 'no problems'}. ${visited.length} screens in ${looks.length} looks, ${Math.round(seconds)} seconds.`,
    `Looks: ${looks.join(', ')}.`,
  ];
  for (const [rule, list] of [...rules].sort((a, b) => b[1].length - a[1].length)) {
    lines.push('', `## ${rule} (${list.length})`);
    for (const group of list) {
      const [f] = group;
      const more = new Set(group.map((g) => `${g.combo}: ${g.state}`));
      lines.push(`- ${f.detail}`, `  - Where: ${f.where || 'the whole window'}${f.text ? `, "${f.text.replace(/\s+/g, ' ')}"` : ''}`, `  - Seen in: ${[...more][0]}${more.size > 1 ? ` and ${more.size - 1} more` : ''}${f.shot ? ` (${f.shot})` : ''}`);
    }
  }
  const allowed = new Map(excused.map((e) => [`${e.rule}|${e.where}|${e.reason}`, e]));
  if (allowed.size) lines.push('', `## Allowed on purpose (${allowed.size})`, ...[...allowed.values()].map((e) => `- ${e.rule} at ${e.where}: ${e.reason}`));
  return { text: `${lines.join('\n')}\n`, rules: groups.size };
}
