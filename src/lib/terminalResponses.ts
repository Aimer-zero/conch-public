import type { Terminal } from "@xterm/xterm";

// xterm's disableStdin also suppresses protocol replies. ConPTY can block
// startup/resize/close waiting for a reply, even in an inactive or Agent pane.
export function registerTerminalResponses(term: Terminal, reply: (data: string) => void) {
  return term.parser.registerCsiHandler({ final: "n" }, (params) => {
    if (params[0] === 6) {
      const { cursorY, cursorX } = term.buffer.active;
      // BusyBox reads CSI 1;3/5 as modified arrows and can consume the next command.
      const ambiguous = cursorY === 0 && (cursorX === 2 || cursorX === 4);
      if (!term.options.disableStdin && !ambiguous) return false;
      reply(`\x1b[${ambiguous ? "01" : cursorY + 1};${cursorX + 1}R`);
      return true;
    }
    if (params[0] === 5 && term.options.disableStdin) {
      reply("\x1b[0n");
      return true;
    }
    return false;
  });
}
