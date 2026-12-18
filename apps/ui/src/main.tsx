import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { PlatformProvider } from './platform';
import { LanguageProvider } from './i18n';
import './styles.css';
import { initializeTheme } from './theme';
import { disableNativeContextMenu } from './contextMenu';

initializeTheme();
disableNativeContextMenu();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <PlatformProvider><LanguageProvider><App /></LanguageProvider></PlatformProvider>
  </StrictMode>,
);
