import { useEffect, useState, type ReactNode } from 'react';

/** Shows nothing at first, so that fast work shows no loading sign. */
export function Later({ children }: { children: ReactNode }) {
  const [due, setDue] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setDue(true), 300);
    return () => clearTimeout(timer);
  }, []);
  return due && children;
}
