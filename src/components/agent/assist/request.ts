import type { RemoteAssistNodeInfo } from "../../../lib/types";

export function assistNodeKey(node: RemoteAssistNodeInfo | null) {
  return JSON.stringify(node && [node.peerId, node.connectedAtMs, node.sasCode]);
}
