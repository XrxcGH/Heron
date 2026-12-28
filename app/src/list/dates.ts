const makeFormats = () => ({
  time: new Intl.DateTimeFormat('en-US', { hour: 'numeric', minute: '2-digit' }),
  day: new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric' }),
  dayAndYear: new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', year: 'numeric' }),
  full: new Intl.DateTimeFormat('en-US', { dateStyle: 'medium', timeStyle: 'short' }),
});
let formats = makeFormats();

/** A format keeps the time zone it was made in, so this makes them again. Call it when the computer may have moved. */
export function readTimeZone(): void {
  formats = makeFormats();
}

/** The time today, the day this year, and the year before that. */
export function shortDate(date: number, now: number): string {
  const then = new Date(date);
  const today = new Date(now);
  if (then.toDateString() === today.toDateString()) return formats.time.format(then);
  return (then.getFullYear() === today.getFullYear() ? formats.day : formats.dayAndYear).format(then);
}

export function fullDate(date: number): string {
  return formats.full.format(date);
}
