import { useCallback, useEffect, useRef, useState } from "react";
import { ipc } from "../../lib/ipc";
import type { Tab } from "../../stores/sessions";

export function useTerminalHistory(sessionId: string, status: Tab["status"]) {
  const [history, setHistory] = useState<string[]>([]);
  const [historyError, setHistoryError] = useState("");
  const historyRef = useRef<string[]>([]);
  const historyRevision = useRef(0);

  useEffect(() => {
    if (status !== "open") return;
    let alive = true;
    const revision = historyRevision.current;
    void ipc
      .terminalHistoryList(sessionId)
      .then((saved) => {
        if (!alive || revision !== historyRevision.current) return;
        historyRef.current = [...new Set([...historyRef.current, ...saved])].slice(0, 200);
        setHistory(historyRef.current);
        setHistoryError("");
      })
      .catch((e) => {
        if (alive) setHistoryError(`历史读取失败：${String(e)}`);
      });
    return () => {
      alive = false;
    };
  }, [sessionId, status]);

  const clearHistory = useCallback(async () => {
    const previous = historyRef.current;
    const revision = ++historyRevision.current;
    historyRef.current = [];
    setHistory([]);
    try {
      await ipc.terminalHistoryClear(sessionId);
      setHistoryError("");
    } catch (e) {
      if (revision === historyRevision.current) {
        historyRef.current = [...new Set([...historyRef.current, ...previous])].slice(0, 200);
        setHistory(historyRef.current);
        setHistoryError(`清空失败：${String(e)}`);
      }
    }
  }, [sessionId]);

  return {
    history,
    setHistory,
    historyError,
    setHistoryError,
    historyRef,
    historyRevision,
    clearHistory,
  };
}
