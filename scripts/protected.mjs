// Stops a release unless only main can use the environment that holds the signing key.
//   node scripts/protected.mjs ENVIRONMENT RULES        with the two answers of GitHub
import { pathToFileURL } from 'node:url';

/** Whether an environment has rules of its own, and exactly one: the branch main. */
export function allowsOnlyMain(environment, { total_count: count, branch_policies: rules }) {
  const own = environment.deployment_branch_policy?.custom_branch_policies === true;
  return own && count === 1 && rules[0].type === 'branch' && rules[0].name === 'main';
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const [environment, rules] = process.argv.slice(2).map((answer) => JSON.parse(answer));
  if (!allowsOnlyMain(environment, rules)) throw new Error('The release environment must allow only the branch main.');
}
