import { useRef, useState, type DragEvent, type ReactNode } from 'react';
import type { PaneId } from '../layout/layout';
import { Icon } from './Icon';
import { Menu, type MenuItem } from './Menu';

export const PANE_NAMES: Record<PaneId, string> = { nav: 'Folders', list: 'Message list', reading: 'Reading pane' };
const DRAG_TYPE = 'application/x-heron-pane';

type Props = {
  id: PaneId;
  title: string;
  menu: MenuItem[];
  /** Extra controls in the head. */
  actions?: ReactNode;
  onDropPane(dragged: PaneId): void;
  children: ReactNode;
};

/** A pane with a head: a grip to drag it by, its title, and a menu to move or hide it. */
export function PaneFrame({ id, title, menu, actions, onDropPane, children }: Props) {
  const [target, setTarget] = useState(false);
  /** A drag does not say what it carries until it drops, so the pane remembers that it is the one. */
  const dragged = useRef(false);

  function onDragOver(event: DragEvent) {
    if (dragged.current || !event.dataTransfer.types.includes(DRAG_TYPE)) return;
    event.preventDefault();
    setTarget(true);
  }

  return (
    <section
      className={`pane pane-${id}${target ? ' drop-target' : ''}`}
      aria-label={PANE_NAMES[id]}
      style={{ gridArea: id }}
      onDragOver={onDragOver}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setTarget(false);
      }}
      onDrop={(event) => {
        setTarget(false);
        const dragged = event.dataTransfer.getData(DRAG_TYPE) as PaneId;
        if (dragged && dragged !== id) onDropPane(dragged);
      }}
    >
      <header className="pane-head">
        <span
          className="grip"
          draggable
          title={`Drag to move the ${PANE_NAMES[id].toLowerCase()}`}
          onDragStart={(event) => {
            dragged.current = true;
            event.dataTransfer.setData(DRAG_TYPE, id);
            event.dataTransfer.effectAllowed = 'move';
            document.documentElement.setAttribute('data-dragging', '');
          }}
          onDragEnd={() => {
            dragged.current = false;
            document.documentElement.removeAttribute('data-dragging');
          }}
        >
          <Icon name="grip" />
        </span>
        <h2 className="pane-title cut" title={title}>{title}</h2>
        {actions}
        <Menu label={`${PANE_NAMES[id]} options`} className="btn ghost icon-only" items={menu} align="end">
          <Icon name="more" />
        </Menu>
      </header>
      {children}
    </section>
  );
}
