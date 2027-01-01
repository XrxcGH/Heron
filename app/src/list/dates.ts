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

/** The formats and `toISOString` throw for a date they cannot read, and that would take the whole window with it. */
const known = (date: number) => typeof date === 'number' && !Number.isNaN(new Date(date).getTime());
const NO_DATE = 'No date';

/** The time today, the day this year, and the year before that. */
export function shortDate(date: number, now: number): string {
  if (!known(date)) return NO_DATE;
  const then = new Date(date);
  const today = new Date(now);
  if (then.toDateString() === today.toDateString()) return formats.time.format(then);
  return (then.getFullYear() === today.getFullYear() ? formats.day : formats.dayAndYear).format(then);
}

/** When something happened, to follow a verb: "at 8:12 PM", with the day first when it was not today. */
export function checkedAt(date: number, now: number): string {
  const at = `at ${formats.time.format(date)}`;
  return new Date(date).toDateString() === new Date(now).toDateString() ? at : `on ${shortDate(date, now)} ${at}`;
}

export function fullDate(date: number): string {
  return known(date) ? formats.full.format(date) : NO_DATE;
}

/** For `<time dateTime>`. */
export function isoDate(date: number): string | undefined {
  return known(date) ? new Date(date).toISOString() : undefined;
}
