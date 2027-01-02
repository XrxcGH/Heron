/** Calls `then` at once when the answer is already here, and later when it is not. */
export function when<T>(answer: T | Promise<T>, then: (value: T) => void, fail: () => void): void {
  if (answer instanceof Promise) answer.then(then, fail);
  else then(answer);
}

/** Asks one thing again whenever it is wanted, but never twice at once. What was wanted meanwhile is asked once, right after. */
export function asker<T>(ask: () => T | Promise<T>, take: (value: T) => void, fail: () => void) {
  let busy = false;
  let again = false;
  let stopped = false;
  function go(): void {
    if (stopped) return;
    if (busy) {
      again = true;
      return;
    }
    busy = true;
    const end = () => {
      busy = false;
      if (!again) return;
      again = false;
      go();
    };
    when(
      ask(),
      (value) => {
        if (!stopped) take(value);
        end();
      },
      () => {
        if (!stopped) fail();
        end();
      },
    );
  }
  return { ask: go, stop: () => void (stopped = true) };
}
