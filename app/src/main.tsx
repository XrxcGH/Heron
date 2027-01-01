import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { loadSettings } from './settings/settings';
import { ErrorScreen } from './shell/ErrorScreen';
import { applyTheme } from './theme/applyTheme';
import './theme/fonts.css';
import './theme/tokens.css';
import './theme/marks.css';
import './theme/base.css';

// Before the first paint, so the window never flashes the wrong theme.
applyTheme(loadSettings(), matchMedia('(prefers-color-scheme: dark)').matches);

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ErrorScreen>
      <App />
    </ErrorScreen>
  </StrictMode>,
);
