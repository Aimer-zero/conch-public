/**
 * SQL & Redis dialect intelligence for CodeMirror 6:
 * - PostgreSQL / MySQL / SQLite dialects wired with live database table -> column schema
 * - Redis CLI command completion with argument signatures and descriptions
 */
import type { Completion, CompletionContext, CompletionResult } from "@codemirror/autocomplete";
import { MySQL, PostgreSQL, SQLite, sql } from "@codemirror/lang-sql";
import type { Extension } from "@codemirror/state";

export type SqlDialectKind = "postgres" | "mysql" | "sqlite";

export function createSqlExtension(
  dialect: SqlDialectKind,
  schema?: Record<string, string[]>,
  defaultTable?: string,
): Extension {
  const cmDialect = dialect === "postgres" ? PostgreSQL : dialect === "mysql" ? MySQL : SQLite;
  return sql({
    dialect: cmDialect,
    schema,
    defaultTable,
    upperCaseKeywords: true,
  });
}

const REDIS_COMMANDS: Array<{ cmd: string; args: string; doc: string }> = [
  { cmd: "PING", args: "[message]", doc: "Test connection liveness." },
  {
    cmd: "INFO",
    args: "[section]",
    doc: "Get server statistics (server, clients, memory, keyspace, replication).",
  },
  { cmd: "DBSIZE", args: "", doc: "Return the number of keys in the selected database." },
  { cmd: "SELECT", args: "index", doc: "Change the selected logical database (0–15)." },
  {
    cmd: "SCAN",
    args: "cursor [MATCH pattern] [COUNT count]",
    doc: "Incrementally iterate keys without blocking Redis.",
  },
  { cmd: "TYPE", args: "key", doc: "Return the data type stored at key." },
  { cmd: "TTL", args: "key", doc: "Return remaining time-to-live in seconds (-1 persistent, -2 missing)." },
  { cmd: "PTTL", args: "key", doc: "Return remaining time-to-live in milliseconds." },
  { cmd: "EXPIRE", args: "key seconds", doc: "Set a timeout in seconds on key." },
  { cmd: "PERSIST", args: "key", doc: "Remove the expiration from key." },
  { cmd: "DEL", args: "key [key ...]", doc: "Delete one or more keys." },
  {
    cmd: "UNLINK",
    args: "key [key ...]",
    doc: "Delete keys asynchronously without blocking the event loop.",
  },
  { cmd: "EXISTS", args: "key [key ...]", doc: "Determine if one or more keys exist." },
  { cmd: "RENAME", args: "key newkey", doc: "Rename a key." },
  { cmd: "GET", args: "key", doc: "Get the string value of a key." },
  { cmd: "SET", args: "key value [EX seconds] [NX|XX]", doc: "Set the string value of a key." },
  { cmd: "MGET", args: "key [key ...]", doc: "Get values of multiple keys in one round trip." },
  { cmd: "INCR", args: "key", doc: "Increment the integer value of a key by one." },
  { cmd: "DECR", args: "key", doc: "Decrement the integer value of a key by one." },
  { cmd: "HGETALL", args: "key", doc: "Get all fields and values in a hash." },
  { cmd: "HGET", args: "key field", doc: "Get the value of a hash field." },
  { cmd: "HSET", args: "key field value [field value ...]", doc: "Set one or more hash fields." },
  { cmd: "HDEL", args: "key field [field ...]", doc: "Delete one or more hash fields." },
  { cmd: "HLEN", args: "key", doc: "Get the number of fields in a hash." },
  { cmd: "LRANGE", args: "key start stop", doc: "Get a range of elements from a list (e.g. 0 -1)." },
  { cmd: "LPUSH", args: "key element [element ...]", doc: "Prepend elements to a list." },
  { cmd: "RPUSH", args: "key element [element ...]", doc: "Append elements to a list." },
  { cmd: "LPOP", args: "key [count]", doc: "Remove and get the first elements in a list." },
  { cmd: "LLEN", args: "key", doc: "Get the length of a list." },
  { cmd: "SMEMBERS", args: "key", doc: "Get all the members in a set." },
  { cmd: "SADD", args: "key member [member ...]", doc: "Add members to a set." },
  { cmd: "SREM", args: "key member [member ...]", doc: "Remove members from a set." },
  { cmd: "SCARD", args: "key", doc: "Get the number of members in a set." },
  { cmd: "ZRANGE", args: "key min max [WITHSCORES]", doc: "Return a range of members in a sorted set." },
  {
    cmd: "ZADD",
    args: "key score member [score member ...]",
    doc: "Add or update members with scores in a sorted set.",
  },
  { cmd: "ZREM", args: "key member [member ...]", doc: "Remove members from a sorted set." },
  { cmd: "ZCARD", args: "key", doc: "Get the number of members in a sorted set." },
  { cmd: "XRANGE", args: "key start end [COUNT count]", doc: "Read entries from a Redis Stream." },
  { cmd: "XLEN", args: "key", doc: "Return the number of entries in a stream." },
  { cmd: "MEMORY USAGE", args: "key", doc: "Estimate memory consumed by key and its value in bytes." },
  { cmd: "SLOWLOG GET", args: "[count]", doc: "Inspect slow command log entries." },
  { cmd: "CLIENT LIST", args: "", doc: "List connected Redis client sessions." },
  { cmd: "CONFIG GET", args: "pattern", doc: "Read live Redis server configuration parameters." },
];

export function redisCompletionSource(context: CompletionContext): CompletionResult | null {
  const word = context.matchBefore(/[A-Za-z_ ]*/);
  if (!word) return null;
  if (word.from === word.to && !context.explicit) return null;
  // Only suggest commands at the start of a line
  const line = context.state.doc.lineAt(context.pos);
  if (word.from > line.from && line.text.slice(0, word.from - line.from).trim().length > 0) {
    return null;
  }
  const options: Completion[] = REDIS_COMMANDS.map((entry) => ({
    label: entry.cmd,
    type: "keyword",
    detail: entry.args,
    info: entry.doc,
    apply: entry.args ? `${entry.cmd} ` : entry.cmd,
  }));
  return { from: word.from, options, validFor: /^[A-Za-z_ ]*$/ };
}
