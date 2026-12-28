// Made-up mail for Stage 1. Every address uses a domain reserved for examples. The same count and date always give the
// same mail.
import type { Account, Conversation, Folder, FolderRef, Mailbox, Message, Person, Tab } from './types';

const ACCOUNTS: Account[] = [
  { id: 'studio', name: 'Studio', address: 'sam@example.com' },
  { id: 'home', name: 'Home', address: 'sam.rivera@example.net' },
  { id: 'club', name: 'Garden club', address: 'sam@example.org' },
];

const person = (name: string, domain: string): Person => ({
  name,
  address: `${name.toLowerCase().normalize('NFD').replace(/[^a-z ]/g, '').replace(/ /g, '.')}@${domain}`,
});

const PEOPLE = [
  'Ana Torres', 'Lee Park', 'Priya Nair', 'Jonah Weiss', 'Mei Lin', 'Omar Haddad', 'Zoë Laurent', 'Tomás Silva',
  'Grace Okafor', 'Nikolai Petrov', 'Hannah Berg', 'Ravi Menon',
].map((name) => person(name, 'example.com'));

const SENDERS: Record<Exclude<Tab, 'people'>, Person[]> = {
  updates: ['Package Tracker', 'City Library', 'Cloud Storage', 'Northside Bank'].map((n) => person(n, 'example.net')),
  newsletters: ['Weekly Garden', 'The Morning Note', 'Maker Digest'].map((n) => person(n, 'example.org')),
  promotions: ['Corner Books', 'Trailhead Outfitters', 'Bean and Leaf'].map((n) => person(n, 'example.net')),
};

type Text = { subject: string; body: string[]; reply?: string[]; file?: string };
const TEXTS: Record<Tab, Text[]> = {
  people: [
    {
      subject: 'Costs for the summer exhibit',
      body: ['Here is the updated sheet. Framing is lower than last year, and printing is about the same.', 'Can you check the second tab before Thursday?'],
      reply: ['Thanks, the second tab looks right to me.', 'One question: does the framing line include glass?'],
      file: 'exhibit-costs.xlsx',
    },
    {
      subject: 'Schedule for next week',
      body: ['Next week works for me. Tuesday morning or any time Thursday is best.'],
      reply: ['Thursday at 10 it is. I will book the small room.'],
    },
    {
      subject: 'Photos from Saturday',
      body: ['I finally sorted the photos. The ones by the lake came out best.', 'Take any you like.'],
      reply: ['These are great. The third one belongs on the front page.'],
      file: 'lake.jpg',
    },
    {
      subject: 'Question about the sign-up sheet',
      body: ['Someone asked whether the workshop has a paper sign-up sheet. Do we still have copies by the door?'],
      reply: ['Yes, in the top drawer. I can print more on Friday.'],
    },
    { subject: 'Lunch on Friday?', body: ['The new place on Third Street has outdoor seating. Noon?'], reply: ['Noon is good. See you there.'] },
    {
      subject: 'Draft of the annual report, with comments from everyone who has read it so far and two open questions',
      body: ['The draft is attached. I marked the two places where we still need a number.', 'Please send changes by the end of the month.'],
      reply: ['I filled in the first number. The second needs the October totals.'],
      file: 'annual-report-draft.docx',
    },
  ],
  updates: [
    { subject: 'Your package arrives today', body: ['Your package is out for delivery and should arrive by 8 PM.'] },
    { subject: 'Your statement is ready', body: ['Your monthly statement is ready to view.'], file: 'statement.pdf' },
    { subject: 'Two items are due soon', body: ['Two items on your card are due on Monday. You can renew them once.'] },
    { subject: 'A folder was shared with you', body: ['Ana Torres shared the folder Summer exhibit with you.'] },
  ],
  newsletters: [
    { subject: 'What to plant this month', body: ['Cool nights are good for greens. Here are five that do well in small beds.'] },
    { subject: 'Five short reads for the weekend', body: ['A quiet collection this week, from tide pools to train maps.'] },
    { subject: 'A birdhouse from one board', body: ['One board, eight cuts, and an afternoon.'] },
  ],
  promotions: [
    { subject: '20% off everything this weekend', body: ['Every shelf, in the shop and online, through Sunday.'] },
    { subject: 'New boots for wet trails', body: ['Three new pairs, tested in a very rainy spring.'] },
    { subject: 'Your free drink is waiting', body: ['You have enough points for any drink on the menu.'] },
  ],
};

/** A small seeded random number generator (mulberry32). */
function random(seed: number): () => number {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const MINUTE = 60_000;

/** `count` sample conversations, the newest a few minutes before `now`. */
export function sampleMail(count: number, now: number): Mailbox {
  const next = random(7);
  const pick = <T>(items: readonly T[]): T => items[Math.floor(next() * items.length)]!;
  const conversations: Conversation[] = [];
  let date = now;

  for (let index = 0; index < count; index++) {
    date -= Math.ceil(next() * 45) * MINUTE;
    const account = pick(ACCOUNTS);
    const me: Person = { name: 'Sam Rivera', address: account.address };
    const roll = next();
    const folder: Folder =
      roll < 0.6 ? 'inbox' : roll < 0.85 ? 'archive' : roll < 0.94 ? 'sent' : roll < 0.95 ? 'drafts' : roll < 0.97 ? 'spam' : 'trash';
    const mine = folder === 'sent' || folder === 'drafts';
    const kind = next();
    const tab: Tab = mine || kind < 0.45 ? 'people' : kind < 0.7 ? 'updates' : kind < 0.85 ? 'newsletters' : 'promotions';
    const text = pick(TEXTS[tab]);
    const other = pick(tab === 'people' ? PEOPLE : SENDERS[tab]);
    const length = tab === 'people' && folder !== 'drafts' ? 1 + Math.floor(next() * 4) : 1;
    const unread = folder === 'inbox' && next() < (index < 40 ? 0.45 : 0.04);

    const messages: Message[] = [];
    for (let m = 0; m < length; m++) {
      const last = m === length - 1;
      // The last message is from me in Sent and Drafts, and from the other person everywhere else.
      const fromMe = (length - 1 - m) % 2 === (mine ? 0 : 1);
      const body = m % 2 === 0 ? text.body : (text.reply ?? text.body);
      messages.push({
        id: `${index}-${m}`,
        from: fromMe ? me : other,
        to: [fromMe ? other : me],
        date: date - (length - 1 - m) * 190 * MINUTE,
        body,
        ...(m > 0 ? { quoted: messages[m - 1]!.body } : {}),
        ...(m === 0 && text.file ? { attachment: { name: text.file, size: `${20 + (index % 900)} KB` } } : {}),
        read: !(last && unread),
      });
    }
    conversations.push({ id: String(index), accountId: account.id, folder, tab, subject: text.subject, starred: next() < 0.05, messages });
  }
  return { accounts: ACCOUNTS, conversations };
}

/** The tab a conversation shows in. Mail from a hidden tab goes to People. */
export function tabOf(conversation: Conversation, hidden: Tab[]): Tab {
  return hidden.includes(conversation.tab) ? 'people' : conversation.tab;
}

/** The conversations in a folder, newest first. `tab` narrows an inbox to one tab. */
export function conversationsIn(box: Mailbox, { account, folder }: FolderRef, tab: Tab | null, hidden: Tab[] = []): Conversation[] {
  return box.conversations.filter(
    (c) => c.folder === folder && (account === 'all' || c.accountId === account) && (tab === null || tabOf(c, hidden) === tab),
  );
}
