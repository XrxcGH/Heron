/** The letter of a pressed key, in lower case. A keyboard for another alphabet gives the letter of the place of the key. frame.js does the same. */
export function letterOf({ key, code }: { key: string; code: string }): string {
  const other = /[^\x00-\x7f]/.test(key) && !/\p{Script=Latin}/u.test(key);
  return (other ? code.replace('Key', '') : key).toLowerCase();
}
