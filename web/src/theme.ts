import baseControlsCss from './base-controls.css?inline';
import './styles.css';
import { registerStandardNodeUis } from './std-nodes-ui';

let cachedSheet: CSSStyleSheet | null = null;

/** Adopts Artflow's base control stylesheet and registers all standard node/value UIs once. */
export function initArtflowTheme(): CSSStyleSheet | null {
  registerStandardNodeUis();
  if (cachedSheet) return cachedSheet;
  if (
    typeof CSSStyleSheet === 'undefined' ||
    typeof document === 'undefined' ||
    !('replaceSync' in CSSStyleSheet.prototype)
  ) {
    return null;
  }
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(baseControlsCss);
  if (Array.isArray(document.adoptedStyleSheets)) {
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }
  cachedSheet = sheet;
  return sheet;
}
