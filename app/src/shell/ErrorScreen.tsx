import { Component, type ReactNode } from 'react';
import { quit } from '../native';
import './shell.css';

type Props = {
  children: ReactNode;
  /** Tests give their own. */
  reload?(): void;
  /** `null` in a browser, which has no Quit. */
  quit?: (() => void) | null;
};

/**
 * A plain screen in place of the empty window that an error in drawing would leave. It asks nothing of the part that
 * failed: no settings and no mail. It never reloads by itself, so an error that comes back cannot loop.
 */
export class ErrorScreen extends Component<Props, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    const { children, reload = () => location.reload(), quit: stop = quit } = this.props;
    if (!this.state.failed) return children;
    return (
      <main className="crash">
        <div role="alertdialog" aria-labelledby="crash-title" aria-describedby="crash-words">
          <h1 id="crash-title">Heron ran into a problem</h1>
          <div id="crash-words">
            <p>Heron has not changed any mail on your mail server.</p>
            <p>Choose Reload to go on. If this screen comes back, {stop ? 'choose Quit Heron, and then start Heron again' : 'close this page and open it again'}.</p>
          </div>
          <div className="dialog-buttons">
            <button type="button" className="btn" autoFocus onClick={() => reload()}>
              Reload
            </button>
            {stop && (
              <button type="button" className="btn" onClick={() => stop()}>
                Quit Heron
              </button>
            )}
          </div>
        </div>
      </main>
    );
  }
}
