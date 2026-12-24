#!/usr/bin/env python3
"""Single-team metadata service. Run behind a TLS reverse proxy; never executes SSH commands."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime, timedelta
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import threading
import time
from urllib.parse import parse_qs, urlsplit
import cluster_access

MAX_BODY = 128 * 1024
ROLES = ('viewer', 'editor', 'admin')


class Problem(Exception):
    def __init__(self, status, message):
        self.status, self.message = status, message


def require(condition, status=400, message='Invalid request'):
    if not condition:
        raise Problem(status, message)


def fields(value, names):
    require(isinstance(value, dict) and set(value) == set(names))


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, 400, 'Duplicate JSON field')
        result[key] = value
    return result


def text(value, limit=256, multiline=False):
    require(isinstance(value, str) and bool(value.strip()) and len(value) <= limit
            and not any(not c.isprintable() and (not multiline or c not in '\n\t') for c in value))
    return value


def incident_target(value, extra):
    optional = ('clusterUid',) if isinstance(value, dict) and 'clusterUid' in value else ()
    fields(value, ('namespace', 'pod', 'uid', 'container', *extra, *optional))
    label = r'[a-z0-9](?:[a-z0-9-]*[a-z0-9])?'
    for key in ('namespace', 'container'):
        require(re.fullmatch(label, text(value[key], 63)) is not None)
    require(all(len(part) <= 63 and re.fullmatch(label, part) for part in text(value['pod'], 253).split('.')))
    require(re.fullmatch(r'[A-Za-z0-9-]{1,128}', text(value['uid'], 128)) is not None)
    if optional:
        require(re.fullmatch(cluster_access.UID, text(value['clusterUid'], 128)) is not None)


def resource(value):
    fields(value, ('kind', 'name', 'data'))
    text(value['name'], 80)
    kind, data = value['kind'], value['data']
    if kind == 'host':
        fields(data, ('host', 'port', 'username', 'group'))
        text(data['host']); text(data['username'])
        require(isinstance(data['group'], str) and len(data['group']) <= 256 and not any(ord(c) < 32 for c in data['group']))
        require(type(data['port']) is int and 1 <= data['port'] <= 65535)
    elif kind == 'template':
        fields(data, ('command', 'description'))
        text(data['command'], 4096)
        require(isinstance(data['description'], str) and len(data['description']) <= 4000 and '\0' not in data['description'])
    elif kind == 'project':
        fields(data, ('directory', 'deployment', 'service', 'instructions'))
        text(data['directory'], 1000)
        require(data['directory'].startswith('/') or re.match(r'^[A-Za-z]:[\\/]', data['directory']))
        for key in ('deployment', 'service', 'instructions'):
            require(isinstance(data[key], str) and len(data[key]) <= 4000 and '\0' not in data[key])
    elif kind in ('incident', 'incidentBundle'):
        optional_query = ('logQuery',) if isinstance(data, dict) and 'logQuery' in data else ()
        if kind == 'incident':
            incident_target(data, ('since', 'before', 'notes', *optional_query))
        else:
            fields(data, ('targets', 'since', 'before', 'notes', *optional_query))
            targets = data['targets']
            require(isinstance(targets, list) and 2 <= len(targets) <= 8)
            for target in targets:
                incident_target(target, ('clusterLabel',))
                text(target['clusterLabel'], 240)
            require(len({(target['uid'], target['container']) for target in targets}) == len(targets))
        try:
            times = [text(data[key], 24) for key in ('since', 'before')]
            require(all(re.fullmatch(r'\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z', stamp) for stamp in times))
            start, end = map(datetime.fromisoformat, times)
            require(timedelta(0) < end - start <= timedelta(days=31))
        except ValueError:
            raise Problem(400, 'Invalid incident time range') from None
        if data['notes'] != '':
            text(data['notes'], 4000, multiline=True)
        if optional_query:
            require('clusterUid' in data if kind == 'incident' else all('clusterUid' in target for target in targets))
            query = data['logQuery']
            optional_keyword = ('keyword',) if isinstance(query, dict) and 'keyword' in query else ()
            fields(query, ('mode', 'previous', *optional_keyword))
            require(query['mode'] in ('retained', 'loki') and type(query['previous']) is bool)
            require(not query['previous'] or query['mode'] == 'retained')
            if optional_keyword:
                keyword = text(query['keyword'], 150)
                require(keyword == keyword.strip() and len(keyword.encode('utf-16-le')) <= 300)
    elif kind == 'cluster':
        fields(data, ('uid', 'namespace', 'notes'))
        require(re.fullmatch(r'[A-Za-z0-9-]{1,128}', text(data['uid'], 128)) is not None)
        require(re.fullmatch(r'[a-z0-9](?:[a-z0-9-]*[a-z0-9])?', text(data['namespace'], 63)) is not None)
        if data['notes'] != '':
            text(data['notes'], 1000, multiline=True)
    elif kind == 'kubeView':
        fields(data, ('kind', 'namespace', 'query', 'notes'))
        text(data['kind'], 80)
        for key, limit in (('namespace', 128), ('query', 512), ('notes', 2000)):
            require(isinstance(data[key], str) and len(data[key]) <= limit and '\0' not in data[key])
    elif kind == 'aiTemplate':
        fields(data, ('targetKind', 'prompt', 'description', 'notes'))
        text(data['prompt'], 4000, multiline=True)
        for key, limit in (('targetKind', 80), ('description', 1000), ('notes', 2000)):
            require(isinstance(data[key], str) and len(data[key]) <= limit and '\0' not in data[key])
    elif kind == 'windowLayout':
        fields(data, ('tabs', 'description', 'notes'))
        text(data['tabs'], 2000, multiline=True)
        for key, limit in (('description', 1000), ('notes', 2000)):
            require(isinstance(data[key], str) and len(data[key]) <= limit and '\0' not in data[key])
    else:
        raise Problem(400, 'Unsupported resource kind')
    return value


@contextmanager
def connect(path):
    c = sqlite3.connect(path, timeout=10)
    c.row_factory = sqlite3.Row
    c.execute('PRAGMA foreign_keys=ON')
    try:
        with c:
            yield c
    finally:
        c.close()


def initialize(path, name):
    text(name, 80)
    path = Path(path)
    require(not path.exists(), 409, 'Database already exists; refusing to replace it')
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    # Exclusive creation prevents a concurrent initializer or symlink from replacing data.
    descriptor = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    os.close(descriptor)
    with connect(path) as c:
        c.executescript('''
          PRAGMA journal_mode=WAL;
          CREATE TABLE members(id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, role TEXT NOT NULL,
                               revision INTEGER NOT NULL DEFAULT 1, active INTEGER NOT NULL DEFAULT 1);
          CREATE TABLE tokens(hash TEXT PRIMARY KEY, member TEXT NOT NULL REFERENCES members(id), expires INTEGER NOT NULL);
          CREATE TABLE resources(seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
                                 kind TEXT NOT NULL, name TEXT NOT NULL, data TEXT NOT NULL,
                                 revision INTEGER NOT NULL DEFAULT 1, deleted INTEGER NOT NULL DEFAULT 0,
                                 updated INTEGER NOT NULL);
          CREATE TABLE audit(id INTEGER PRIMARY KEY AUTOINCREMENT, actor TEXT NOT NULL,
                             action TEXT NOT NULL, target TEXT NOT NULL, created INTEGER NOT NULL);
          CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit BEGIN SELECT RAISE(ABORT,'append only'); END;
          CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit BEGIN SELECT RAISE(ABORT,'append only'); END;
          PRAGMA user_version=1;
        ''')
        member = secrets.token_hex(16)
        c.execute('INSERT INTO members(id,name,role) VALUES(?,?,?)', (member, name, 'admin'))
        token = issue(c, member)
        audit(c, member, 'bootstrap', member)
    return token


def audit(c, actor, action, target):
    c.execute('INSERT INTO audit(actor,action,target,created) VALUES(?,?,?,?)', (actor, action, target, int(time.time())))


def issue(c, member):
    token = secrets.token_urlsafe(32)
    c.execute('INSERT INTO tokens VALUES(?,?,?)', (hashlib.sha256(token.encode()).hexdigest(), member, int(time.time()) + 7 * 86400))
    return token


class Service(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128

    def __init__(self, address, path, cluster_config=None):
        with connect(path) as c:
            require(c.execute('PRAGMA user_version').fetchone()[0] == 1, 500, 'Unsupported database schema')
            cluster_access.setup(c)
            c.execute('''CREATE TABLE IF NOT EXISTS incident_reviews(
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                incident TEXT NOT NULL REFERENCES resources(id), revision INTEGER NOT NULL,
                member TEXT NOT NULL REFERENCES members(id), version INTEGER NOT NULL,
                outcome TEXT NOT NULL, note TEXT NOT NULL, updated INTEGER NOT NULL,
                UNIQUE(incident, revision, member))''')
            c.execute('''CREATE INDEX IF NOT EXISTS incident_review_page
                ON incident_reviews(incident, revision, seq DESC)''')
            c.execute('''CREATE TABLE IF NOT EXISTS spaces(
                id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE,
                description TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL)''')
            c.execute(
                "INSERT OR IGNORE INTO spaces(id,name,description,created) VALUES('default','Default Space','',0)"
            )
            resource_cols = {row['name'] for row in c.execute('PRAGMA table_info(resources)')}
            if 'space_id' not in resource_cols:
                c.execute("ALTER TABLE resources ADD COLUMN space_id TEXT NOT NULL DEFAULT 'default'")
            c.execute('CREATE INDEX IF NOT EXISTS resources_space_seq ON resources(space_id, deleted, seq)')
        self.path = path
        self.clusters = cluster_access.configured_clusters(cluster_config)
        self.slots = threading.BoundedSemaphore(32)
        self.review_slots = threading.BoundedSemaphore(24)
        self.failure_lock = threading.Lock()
        self.failures = {}
        super().__init__(address, Handler)

    def process_request(self, request, address):
        if not self.slots.acquire(timeout=0.25):
            request.close()
            return
        try:
            super().process_request(request, address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()


class Handler(BaseHTTPRequestHandler):
    server_version = 'ConchTeam/1'
    sys_version = ''

    def setup(self):
        super().setup()
        self.connection.settimeout(15)

    def log_message(self, *_):
        pass  # HTTP paths, headers and one-time tokens never enter access logs.

    def respond(self, status, value):
        data = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json; charset=utf-8')
        self.send_header('Content-Length', str(len(data)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('X-Content-Type-Options', 'nosniff')
        if status == 503:
            self.send_header('X-Conch-Review-Busy', '1')
        self.send_header('Connection', 'close')
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self): self.dispatch('GET')
    def do_POST(self): self.dispatch('POST')
    def do_PUT(self): self.dispatch('PUT')
    def do_DELETE(self): self.dispatch('DELETE')

    def dispatch(self, method):
        try:
            require(not self.headers.get('Origin'), 403, 'Browser-origin requests are not supported')
            require(not self.headers.get('Transfer-Encoding') and len(self.headers.get_all('Content-Length', [])) <= 1)
            endpoint = urlsplit(self.path)
            require(len(self.path) <= 2048 and not endpoint.scheme and not endpoint.netloc)
            body = None
            if method != 'GET':
                require(self.headers.get('Content-Type') == 'application/json', 415, 'JSON required')
                size = self.headers.get('Content-Length', '')
                require(size.isdigit() and 0 < int(size) <= MAX_BODY, 413, 'Body too large or missing')
                try:
                    body = json.loads(self.rfile.read(int(size)), object_pairs_hook=unique_object)
                except (ValueError, UnicodeError, RecursionError):
                    raise Problem(400, 'Invalid JSON')
            now, peer = time.monotonic(), self.client_address[0]
            with self.server.failure_lock:
                self.server.failures = {k: v for k, v in self.server.failures.items() if now - v[0] < 60}
            headers = self.headers.get_all('Authorization', [])
            require(len(headers) == 1 and re.fullmatch(r'Bearer [A-Za-z0-9_-]{43}', headers[0]), 401, 'Authentication required')
            review_lookup = endpoint.path.startswith('/v1/incident-access/') or (
                method == 'GET' and endpoint.path.startswith('/v1/incident-reviews/')) or (
                method == 'POST' and endpoint.path.startswith('/v1/cluster-access/') and endpoint.path.endswith('/review'))
            with connect(self.server.path) as c:
                c.execute('BEGIN' if review_lookup else 'BEGIN IMMEDIATE')
                member = c.execute('''SELECT m.* FROM tokens t JOIN members m ON m.id=t.member
                                      WHERE t.hash=? AND t.expires>? AND m.active=1''',
                                   (hashlib.sha256(headers[0][7:].encode()).hexdigest(), int(time.time()))).fetchone()
                if not member:
                    with self.server.failure_lock:
                        # Bounded even if the service is reached directly by many addresses.
                        if len(self.server.failures) >= 4096: self.server.failures.pop(next(iter(self.server.failures)))
                        start, count = self.server.failures.get(peer, (now, 0))
                        require(count < 20, 429, 'Authentication rate limit; retry later')
                        self.server.failures[peer] = (start, count + 1)
                    raise Problem(401, 'Invalid, revoked or expired credential')
                status, result = self.route(c, dict(member), method, endpoint.path, parse_qs(endpoint.query, strict_parsing=True), body)
            if callable(result):
                # Leave handler capacity for access checks and revocations when upstream reads are slow.
                require(self.server.review_slots.acquire(blocking=False), 503, 'Team evidence review is busy')
                try:
                    result = result()
                finally:
                    self.server.review_slots.release()
                with connect(self.server.path) as c:
                    c.execute('BEGIN IMMEDIATE')
                    require(c.execute('SELECT 1 FROM tokens t JOIN members m ON m.id=t.member WHERE t.hash=? AND t.expires>? AND m.active=1',
                                      (hashlib.sha256(headers[0][7:].encode()).hexdigest(), int(time.time()))).fetchone(), 401, 'Credential was revoked')
                    batch = getattr(self, 'review_batch', None)
                    if batch is None:
                        require(self.review_grant_valid(c, member['id'], self.review_resource, self.review_grant, self.review_target),
                                403, 'Review access was revoked, expired or changed')
                    if getattr(self, 'review_incident', None):
                        incident, revision = self.review_incident
                        require(c.execute("SELECT 1 FROM resources WHERE id=? AND revision=? AND deleted=0",
                                          (incident, revision)).fetchone(), 404, 'Incident was revoked or changed')
                    if batch is None:
                        audit(c, member['id'], 'cluster.review', self.review_grant)
                    else:
                        for item, scope in zip(result['items'], batch, strict=True):
                            if scope is not None and not self.review_grant_valid(c, member['id'], *scope):
                                item.pop('data', None)
                                item['error'] = 'access'
                            elif scope is not None and 'data' in item:
                                audit(c, member['id'], 'cluster.review', scope[1])
            self.respond(status, result)
        except Problem as e:
            self.respond(e.status, {'error': e.message})
        except cluster_access.AccessError as e:
            self.respond(502, {'error': str(e)})
        except (sqlite3.Error, ValueError, TypeError):
            self.respond(409, {'error': 'Request conflicted or data unavailable; refresh before retrying'})
        except (BrokenPipeError, ConnectionError, TimeoutError):
            self.close_connection = True

    def route(self, c, member, method, path, query, body):
        actor, role = member['id'], member['role']
        review = re.fullmatch(r'/v1/incident-reviews/([0-9a-f]{32})', path)
        if review:
            return self.incident_reviews(c, actor, method, review[1], query, body)
        access = re.fullmatch(r'/v1/cluster-access/([0-9a-f]{32})(?:/(review|[0-9a-f]{32}))?', path)
        if access:
            require(not query)
            return self.cluster_route(c, actor, role, method, *access.groups(), body)
        incident = re.fullmatch(r'/v1/incident-access/([0-9a-f]{32})', path)
        if incident:
            require(not query)
            return self.incident_access(c, actor, method, incident[1], body)
        if path == '/v1/me' and method == 'GET':
            require(not query)
            return 200, {**member, 'incidentClusterUid': True, 'incidentLogQuery': True, 'incidentBundleLogQuery': True, 'spaces': True}
        if path == '/v1/spaces':
            require(not query)
            if method == 'GET':
                rows = c.execute('''SELECT s.id, s.name, s.description, s.created,
                    (SELECT count(*) FROM resources r
                     WHERE r.space_id=s.id AND r.deleted=0
                       AND r.kind NOT IN ('incident','incidentBundle','cluster')) AS resource_count
                    FROM spaces s
                    ORDER BY CASE WHEN s.id='default' THEN 0 ELSE 1 END, s.name''').fetchall()
                return 200, {'items': [{
                    'id': r['id'], 'name': r['name'], 'description': r['description'],
                    'created': r['created'], 'resourceCount': r['resource_count'],
                } for r in rows]}
            require(role == 'admin', 403, 'Administrator required')
            if method == 'POST':
                fields(body, ('name', 'description'))
                name = text(body['name'], 64)
                require(isinstance(body['description'], str) and len(body['description']) <= 240
                        and not any(ord(ch) < 32 and ch != '\n' for ch in body['description']))
                require(c.execute('SELECT count(*) FROM spaces').fetchone()[0] < 64, 409, 'Space limit reached')
                sid = secrets.token_hex(16)
                now = int(time.time())
                c.execute('INSERT INTO spaces(id,name,description,created) VALUES(?,?,?,?)',
                          (sid, name, body['description'], now))
                audit(c, actor, 'space.create', sid)
                return 201, {'id': sid, 'name': name, 'description': body['description'], 'created': now, 'resourceCount': 0}
        space_match = re.fullmatch(r'/v1/spaces/(default|[0-9a-f]{32})', path)
        if space_match:
            require(role == 'admin', 403, 'Administrator required')
            require(not query)
            sid = space_match[1]
            existing = c.execute('SELECT * FROM spaces WHERE id=?', (sid,)).fetchone()
            require(existing is not None, 404, 'Space not found')
            if method == 'PUT':
                fields(body, ('name', 'description'))
                name = text(body['name'], 64)
                require(isinstance(body['description'], str) and len(body['description']) <= 240
                        and not any(ord(ch) < 32 and ch != '\n' for ch in body['description']))
                c.execute('UPDATE spaces SET name=?,description=? WHERE id=?', (name, body['description'], sid))
                audit(c, actor, 'space.update', sid)
                cnt = c.execute(
                    "SELECT count(*) FROM resources WHERE space_id=? AND deleted=0 AND kind NOT IN ('incident','incidentBundle','cluster')",
                    (sid,),
                ).fetchone()[0]
                return 200, {'id': sid, 'name': name, 'description': body['description'], 'created': existing['created'], 'resourceCount': cnt}
            if method == 'DELETE':
                require(sid != 'default', 409, 'Default space cannot be deleted')
                in_use = c.execute('SELECT count(*) FROM resources WHERE space_id=? AND deleted=0', (sid,)).fetchone()[0]
                require(in_use == 0, 409, 'Space still contains active shared resources')
                c.execute('DELETE FROM spaces WHERE id=?', (sid,))
                audit(c, actor, 'space.delete', sid)
                return 200, {'revoked': True}
        if path == '/v1/members':
            require(role == 'admin', 403, 'Administrator required')
            if method == 'GET':
                require(not query)
                return 200, {'items': [dict(r) for r in c.execute('SELECT * FROM members ORDER BY name')]}
            if method == 'POST':
                fields(body, ('name', 'role')); text(body['name'], 80)
                require(body['role'] in ROLES)
                require(c.execute('SELECT count(*) FROM members').fetchone()[0] < 200, 409, 'Member limit reached')
                target = secrets.token_hex(16)
                c.execute('INSERT INTO members(id,name,role) VALUES(?,?,?)', (target, body['name'], body['role']))
                token = issue(c, target); audit(c, actor, 'member.create', target)
                return 201, {'id': target, 'token': token, 'expiresInDays': 7}
        match = re.fullmatch(r'/v1/members/([0-9a-f]{32})(/token)?', path)
        if match:
            require(role == 'admin', 403, 'Administrator required')
            target = match[1]
            existing = c.execute('SELECT * FROM members WHERE id=?', (target,)).fetchone()
            require(existing is not None, 404, 'Member not found')
            if match[2] and method == 'POST':
                fields(body, ('revision',)); require(type(body['revision']) is int and body['revision'] == existing['revision'], 409, 'Member changed')
                require(existing['active'] == 1, 409, 'Member revoked')
                c.execute('DELETE FROM tokens WHERE member=?', (target,))
                token = issue(c, target)
                c.execute('UPDATE members SET revision=revision+1 WHERE id=?', (target,))
                audit(c, actor, 'member.rotate', target)
                return 200, {'token': token, 'expiresInDays': 7}
            if not match[2] and method == 'PUT':
                fields(body, ('role', 'active', 'revision'))
                require(body['role'] in ROLES and type(body['active']) is bool)
                require(type(body['revision']) is int and body['revision'] == existing['revision'], 409, 'Member changed')
                if existing['role'] == 'admin' and existing['active'] and (body['role'] != 'admin' or not body['active']):
                    require(c.execute("SELECT count(*) FROM members WHERE role='admin' AND active=1").fetchone()[0] > 1, 409, 'Keep at least one active administrator')
                c.execute('UPDATE members SET role=?,active=?,revision=revision+1 WHERE id=?', (body['role'], int(body['active']), target))
                if not body['active']:
                    c.execute('DELETE FROM tokens WHERE member=?', (target,))
                    c.execute('UPDATE cluster_grants SET revoked=1 WHERE member=?', (target,))
                audit(c, actor, 'member.update', target)
                return 200, {'updated': True}
        if path == '/v1/resources':
            if method == 'GET':
                require(set(query) <= {'after', 'kind', 'space'} and len(query.get('after', ['0'])) == 1)
                after = query.get('after', ['0'])[0]
                kind = query.get('kind', [])
                space_q = query.get('space', [])
                require(kind in ([], ['incident'], ['cluster']))
                require(len(space_q) <= 1)
                space_filter = None
                if space_q:
                    space_filter = space_q[0]
                    require(re.fullmatch(r'default|[0-9a-f]{32}', space_filter) is not None)
                require(after.isdigit() and len(after) <= 15)
                if kind == ['incident'] and self.headers.get('X-Conch-Incident-Bundle') == '1':
                    rows = list(c.execute("SELECT * FROM resources WHERE seq>? AND deleted=0 AND kind IN ('incident','incidentBundle') ORDER BY seq LIMIT 51", (int(after),)))
                elif kind:
                    rows = list(c.execute('SELECT * FROM resources WHERE seq>? AND deleted=0 AND kind=? ORDER BY seq LIMIT 51', (int(after), kind[0])))
                elif space_filter is not None:
                    rows = list(c.execute(
                        "SELECT * FROM resources WHERE seq>? AND deleted=0 AND space_id=? AND kind NOT IN ('incident','incidentBundle','cluster') ORDER BY seq LIMIT 51",
                        (int(after), space_filter),
                    ))
                else:
                    rows = list(c.execute("SELECT * FROM resources WHERE seq>? AND deleted=0 AND kind NOT IN ('incident','incidentBundle','cluster') ORDER BY seq LIMIT 51", (int(after),)))
                return 200, {'items': [self.document(r) for r in rows[:50]], 'next': rows[49]['seq'] if len(rows) > 50 else None}
            require(role in ('editor', 'admin'), 403, 'Editor required')
            if method == 'POST':
                require(not query)
                target = secrets.token_hex(16)
                space_id = 'default'
                if isinstance(body, dict):
                    allowed_extra = [k for k in ('id', 'spaceId') if k in body]
                    if allowed_extra:
                        fields(body, ('kind', 'name', 'data', *allowed_extra))
                    if 'id' in body:
                        require(isinstance(body['id'], str) and re.fullmatch(r'[0-9a-f]{32}', body['id']))
                        target = body['id']
                    if 'spaceId' in body:
                        require(isinstance(body['spaceId'], str) and re.fullmatch(r'default|[0-9a-f]{32}', body['spaceId']))
                        space_id = body['spaceId']
                    if allowed_extra:
                        body = {k: v for k, v in body.items() if k not in ('id', 'spaceId')}
                resource(body)
                require(c.execute('SELECT 1 FROM spaces WHERE id=?', (space_id,)).fetchone() is not None, 404, 'Space not found')
                require('logQuery' not in body['data'] or self.supports_log_query(body['kind']),
                        409, 'Upgrade Conch before publishing an incident log query')
                existing = c.execute('SELECT * FROM resources WHERE id=?', (target,)).fetchone()
                if existing:
                    require(not existing['deleted'] and existing['kind'] == body['kind'] and existing['name'] == body['name'] and existing['space_id'] == space_id and json.loads(existing['data']) == body['data'], 409, 'Create request already used; refresh before retrying')
                    return 200, self.document(existing)
                require(c.execute('SELECT count(*) FROM resources').fetchone()[0] < 10000, 409, 'Resource limit reached')
                c.execute('INSERT INTO resources(id,kind,name,data,space_id,updated) VALUES(?,?,?,?,?,?)', (target, body['kind'], body['name'], json.dumps(body['data']), space_id, int(time.time())))
                audit(c, actor, 'resource.create', target)
                return 201, self.document(c.execute('SELECT * FROM resources WHERE id=?', (target,)).fetchone())
        match = re.fullmatch(r'/v1/resources/([0-9a-f]{32})', path)
        if match:
            require(not query)
            target = match[1]
            row = c.execute('SELECT * FROM resources WHERE id=? AND deleted=0', (target,)).fetchone()
            require(row is not None, 404, 'Resource unavailable or sharing revoked')
            if method == 'GET':
                audit(c, actor, 'resource.read', target)
                document = self.document(row)
                if self.headers.get('X-Conch-Incident-Open') == '1' and row['kind'] in ('incident', 'incidentBundle'):
                    _, document['reviewAccess'] = self.incident_access(c, actor, 'GET', target, None)
                    document['reviewAccess']['combinedHistory'] = True
                    if document['kind'] == 'incidentBundle':
                        document['reviewAccess']['batchHistory'] = True
                    if document['data'].get('logQuery', {}).get('mode') == 'retained':
                        document['reviewAccess']['retainedHistory'] = True
                    document['reviewReceipts'] = self.review_page(c, target, row['revision'], actor)
                return 200, document
            require(role in ('editor', 'admin'), 403, 'Editor required')
            if method in ('PUT', 'DELETE'):
                fields(body, ('revision', 'resource') if method == 'PUT' else ('revision',))
                require(type(body['revision']) is int and body['revision'] == row['revision'], 409, 'Resource changed; refresh and merge before saving')
                if method == 'PUT':
                    value = resource(body['resource'])
                    require(value['kind'] == row['kind'], 409, 'Resource kind cannot change')
                    require(not ('logQuery' in value['data'] or 'logQuery' in json.loads(row['data']))
                            or self.supports_log_query(row['kind']),
                            409, 'Upgrade Conch before editing an incident log query')
                    c.execute('UPDATE resources SET name=?,data=?,revision=revision+1,updated=? WHERE id=?', (value['name'], json.dumps(value['data']), int(time.time()), target))
                    result = self.document(c.execute('SELECT * FROM resources WHERE id=?', (target,)).fetchone())
                else:
                    c.execute("UPDATE resources SET deleted=1,data='{}',revision=revision+1,updated=? WHERE id=?", (int(time.time()), target))
                    if row['kind'] in ('incident', 'incidentBundle'):
                        c.execute('DELETE FROM incident_reviews WHERE incident=?', (target,))
                    result = {'revoked': True}
                audit(c, actor, 'resource.update' if method == 'PUT' else 'resource.revoke', target)
                return 200, result
        if path == '/v1/ops-audit' and method == 'POST':
            require(role in ('editor', 'admin'), 403, 'Editor required')
            require(not query)
            fields(body, ('key', 'operation', 'target', 'outcome'))
            text(body['key'], 16)
            text(body['operation'], 32)
            text(body['target'], 380)
            require(re.fullmatch(r'[0-9a-f]{16}', body['key']) is not None)
            require(body['outcome'] in ('ok', 'failed'))
            require(body['operation'] in (
                'Docker start', 'Docker stop', 'Docker restart', 'Docker rm',
                'Kubernetes edit', 'Kubernetes cordon', 'Kubernetes uncordon', 'Kubernetes drain',
                'Kubernetes restart', 'Kubernetes scale', 'Kubernetes deployment-change',
                'Helm install', 'Helm upgrade', 'Helm rollback', 'Compose release', 'Compose recover',
            ))
            c.execute('CREATE TABLE IF NOT EXISTS operation_audit_keys(actor TEXT NOT NULL, key TEXT NOT NULL, PRIMARY KEY(actor, key))')
            inserted = c.execute('INSERT OR IGNORE INTO operation_audit_keys(actor,key) VALUES(?,?)', (actor, body['key']))
            if inserted.rowcount:
                action = 'operation.' + body['operation'].lower().replace(' ', '.') + '.' + body['outcome']
                audit(c, actor, action, body['target'])
            return 200, {'recorded': True}
        if path == '/v1/audit' and method == 'GET':
            require(role == 'admin', 403, 'Administrator required')
            require(set(query) <= {'before'} and len(query.get('before', ['999999999999999'])) == 1)
            before = query.get('before', ['999999999999999'])[0]
            require(before.isdigit() and len(before) <= 15)
            rows = list(c.execute('SELECT * FROM audit WHERE id<? ORDER BY id DESC LIMIT 51', (int(before),)))
            return 200, {'items': [dict(r) for r in rows[:50]], 'next': rows[49]['id'] if len(rows) > 50 else None}
        raise Problem(404, 'Endpoint not found')

    def cluster_route(self, db, actor, role, method, shared, operation, body):
        entry = cluster_access.eligible(db, shared)
        require(entry is not None, 404, 'Shared cluster was removed')
        target, revision = entry
        cluster = self.server.clusters.get(target['uid'])
        if method == 'GET' and operation is None:
            own = cluster_access.active_grant(db, shared, actor)
            grants = db.execute('''SELECT cluster_grants.id, member, expires, members.name
                FROM cluster_grants JOIN members ON members.id=member
                WHERE resource=? AND revoked=0 AND expires>? AND resource_revision=? AND members.active=1 ORDER BY expires LIMIT 200''',
                                (shared, int(time.time()), revision)).fetchall() if role == 'admin' else []
            return 200, {'configured': cluster is not None, 'own': dict(own) if own else None, 'items': [dict(row) for row in grants]}
        if method == 'POST' and operation is None:
            require(role == 'admin', 403, 'Administrator required')
            require(cluster is not None, 409, 'Cluster review is not configured')
            fields(body, ('member', 'minutes'))
            require(isinstance(body['member'], str) and re.fullmatch(cluster_access.IDENTIFIER, body['member']))
            require(type(body['minutes']) is int and 1 <= body['minutes'] <= 60)
            require(db.execute('SELECT 1 FROM members WHERE active=1 AND id=?', (body['member'],)).fetchone(), 404, 'Member unavailable')
            grant, created = cluster_access.create_grant(db, shared, revision, body['member'], actor, body['minutes'])
            if created: audit(db, actor, 'cluster.grant', grant['id'])
            return 200, grant
        if method == 'DELETE' and operation and operation != 'review':
            require(role == 'admin', 403, 'Administrator required')
            fields(body, ())
            changed = db.execute('UPDATE cluster_grants SET revoked=1 WHERE id=? AND resource=? AND revoked=0', (operation, shared))
            if changed.rowcount:
                audit(db, actor, 'cluster.revoke', operation)
            return 200, {'revoked': True}
        if method == 'POST' and operation == 'review':
            grant = cluster_access.active_grant(db, shared, actor)
            require(grant is not None, 403, 'Review access was revoked or expired')
            require(cluster is not None, 409, 'Cluster review is not configured')
            if isinstance(body, dict) and body.get('kind') == 'pods':
                fields(body, ('kind',))
            else:
                fields(body, ('kind', 'pod', 'uid', 'container'))
                require(body['kind'] == 'logs')
                for key, pattern in (('pod', r'[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?'), ('uid', cluster_access.UID), ('container', cluster_access.LABEL)):
                    require(isinstance(body[key], str) and re.fullmatch(pattern, body[key]))
            def query(cluster):
                namespace = target['namespace']
                if body['kind'] == 'pods':
                    return cluster.pods(namespace)
                return cluster.logs(namespace, body['pod'], body['uid'], body['container'])
            return self.cluster_review(shared, grant['id'], entry, cluster, query)
        raise Problem(404, 'Endpoint not found')

    @staticmethod
    def review_page(db, incident, revision, actor, before=10**15):
        select = '''SELECT r.seq, r.member, m.name, r.version, r.outcome, r.note, r.updated
            FROM incident_reviews r JOIN members m ON m.id=r.member
            WHERE r.incident=? AND r.revision=?'''
        own = db.execute(select + ' AND r.member=?', (incident, revision, actor)).fetchone()
        rows = db.execute(select + ' AND r.seq<? ORDER BY r.seq DESC LIMIT 21', (incident, revision, before)).fetchall()
        return {'revision': revision, 'own': dict(own) if own else None, 'items': [dict(row) for row in rows[:20]],
                'next': rows[19]['seq'] if len(rows) > 20 else None}

    def incident_reviews(self, db, actor, method, incident, query, body):
        resource = db.execute('''SELECT revision FROM resources WHERE id=? AND deleted=0
            AND kind IN ('incident','incidentBundle')''', (incident,)).fetchone()
        require(resource, 404, 'Incident unavailable or revoked')
        revision = resource['revision']
        if method == 'GET':
            before = query.get('before', [str(10**15 - 1)])
            require(set(query) <= {'before'} and len(before) == 1 and re.fullmatch(r'[1-9][0-9]{0,14}', before[0]))
            return 200, self.review_page(db, incident, revision, actor, int(before[0]))
        require(method == 'POST', 404, 'Endpoint not found')
        require(not query)
        fields(body, ('revision', 'version', 'outcome', 'note'))
        require(type(body['revision']) is int and body['revision'] == revision, 409, 'Incident changed')
        version, outcome, note = body['version'], body['outcome'], body['note']
        require(type(version) is int and 0 <= version < 10**15)
        require(outcome in ('confirmed', 'followup', 'blocked'))
        if note != '':
            text(note, 1000, multiline=True)
        current = db.execute('''SELECT version, outcome, note FROM incident_reviews
            WHERE incident=? AND revision=? AND member=?''', (incident, revision, actor)).fetchone()
        if current and current['version'] in (version, version + 1) and current['outcome'] == outcome and current['note'] == note:
            return 200, self.review_page(db, incident, revision, actor)
        require((current['version'] if current else 0) == version, 409, 'Review changed; reload before saving')
        if current:
            db.execute('''UPDATE incident_reviews SET version=?, outcome=?, note=?, updated=?
                WHERE incident=? AND revision=? AND member=?''',
                (version + 1, outcome, note, int(time.time()), incident, revision, actor))
        else:
            db.execute('''INSERT INTO incident_reviews(incident, revision, member, version, outcome, note, updated)
                VALUES(?,?,?,?,?,?,?)''', (incident, revision, actor, 1, outcome, note, int(time.time())))
        audit(db, actor, 'incident.review.record', incident)
        return 200, self.review_page(db, incident, revision, actor)

    def incident_access(self, db, actor, method, incident, body):
        record = db.execute("SELECT kind, data, revision FROM resources WHERE kind IN ('incident','incidentBundle') AND id=? AND deleted=0",
                            (incident,)).fetchone()
        require(record, 404, 'Incident unavailable or revoked')
        data = json.loads(record['data'])
        targets = data['targets'] if record['kind'] == 'incidentBundle' else [data]
        if method == 'GET':
            rows = db.execute('''SELECT r.id, r.name, r.data, g.id AS grant_id, g.expires FROM cluster_grants g
                JOIN resources r ON r.id=g.resource AND r.revision=g.resource_revision
                WHERE g.member=? AND g.revoked=0 AND g.expires>? AND r.kind='cluster' AND r.deleted=0
                ORDER BY r.name''', (actor, int(time.time())))
            items = []
            for row in rows:
                scope = json.loads(row['data'])
                if scope['uid'] in self.server.clusters and any(self.incident_scope_matches(target, scope) for target in targets):
                    cluster = self.server.clusters[scope['uid']]
                    items.append({'id': row['id'], 'name': row['name'], 'namespace': scope['namespace'], 'clusterUid': scope['uid'],
                                  'grantId': row['grant_id'], 'expires': row['expires'],
                                  'archive': 'loki' in cluster.telemetry, 'metrics': 'prometheus' in cluster.telemetry})
                if len(items) == 200:
                    break
            return 200, {'items': items}
        require(method == 'POST', 404, 'Endpoint not found')
        self.review_incident = (incident, record['revision'])
        if isinstance(body, dict) and body.get('kind') == 'batchHistory':
            return self.incident_batch(db, actor, record, data, targets, body)
        return self.cluster_review(*self.prepare_incident_read(db, actor, record, data, targets, body))

    def prepare_incident_read(self, db, actor, record, data, targets, body, pin=False):
        combined = isinstance(body, dict) and body.get('kind') in ('history', 'retainedHistory')
        fields(body, ('kind', 'shared', 'target', 'revision') + (('grantId',) if combined or pin else ()))
        require(body['kind'] in ('details', 'events', 'logs', 'archive', 'metrics', 'history', 'retainedHistory'))
        require(type(body['revision']) is int and body['revision'] == record['revision'], 409, 'Incident changed')
        require(type(body['target']) is int and 0 <= body['target'] < len(targets))
        require(isinstance(body['shared'], str) and re.fullmatch(cluster_access.IDENTIFIER, body['shared']))
        source = targets[body['target']]
        if record['kind'] == 'incidentBundle' and 'logQuery' in data:
            source = {**source, 'logQuery': data['logQuery']}
        shared = body['shared']
        entry = cluster_access.eligible(db, shared)
        grant = cluster_access.active_grant(db, shared, actor)
        require(entry and grant and self.incident_scope_matches(source, entry[0]), 403, 'No active grant for this incident cluster and namespace')
        retained_history = body['kind'] == 'retainedHistory'
        if retained_history:
            require(self.supports_log_query(record['kind'])
                    and source.get('logQuery', {}).get('mode') == 'retained', 400, 'Use the published incident log source')
        if 'logQuery' in source:
            if record['kind'] == 'incidentBundle' or self.supports_log_query(record['kind']):
                mode = source['logQuery']['mode']
                require((mode != 'retained' or body['kind'] not in ('archive', 'history'))
                        and (mode != 'loki' or body['kind'] != 'logs'), 400, 'Use the published incident log source')
            else:
                source = {key: value for key, value in source.items() if key != 'logQuery'}
        if combined or pin:
            require(body['grantId'] == grant['id'], 403, 'Review access was replaced')
        cluster = self.server.clusters.get(entry[0]['uid'])
        require(cluster is not None, 409, 'Cluster review is not configured')
        window = (data['since'], data['before'])

        def query(cluster):
            if not combined:
                return cluster.incident(body['kind'], source, window)
            return self.combined_history(cluster, source, window, record['revision'], grant['id'],
                                         'logs' if retained_history else 'archive')

        return shared, grant['id'], entry, cluster, query

    def incident_batch(self, db, actor, record, data, targets, body):
        fields(body, ('kind', 'revision', 'targets'))
        revision = body['revision']
        require(type(revision) is int and revision == record['revision'], 409, 'Incident changed')
        require(isinstance(body['targets'], list) and 2 <= len(body['targets']) <= 8)
        prepared, seen = [], set()
        for row in body['targets']:
            fields(row, ('target', 'shared', 'grantId', 'kind'))
            index = row['target']
            require(type(index) is int and 0 <= index < len(targets) and index not in seen)
            require(all(isinstance(row[field], str) and re.fullmatch(cluster_access.IDENTIFIER, row[field])
                        for field in ('shared', 'grantId')))
            require(row['kind'] in ('logs', 'archive', 'metrics', 'history', 'retainedHistory'))
            seen.add(index)
            reply = {field: row[field] for field in ('target', 'shared', 'grantId', 'kind')}
            try:
                scope = self.prepare_incident_read(db, actor, record, data, targets, {**row, 'revision': revision}, pin=True)
            except Problem as error:
                if error.status not in (403, 409):
                    raise
                scope = None
                reply['error'] = 'access' if error.status == 403 else 'unavailable'
            prepared.append((reply, scope, row['kind']))
        self.review_batch = [scope[:3] if scope is not None else None for _, scope, _ in prepared]

        def read(item):
            reply, scope, kind = item
            if scope is not None:
                try:
                    data = self.read_cluster(*scope[2:])
                    reply['data'] = data if kind in ('history', 'retainedHistory') else {kind: data}
                except Problem:
                    reply['error'] = 'access'
                except cluster_access.AccessError:
                    reply['error'] = 'unavailable'
            return reply

        def review():
            slots = self.server.review_slots
            if not slots.acquire(blocking=False):
                return {'revision': revision, 'items': list(map(read, prepared))}
            try:
                with ThreadPoolExecutor(max_workers=2) as pool:
                    return {'revision': revision, 'items': list(pool.map(read, prepared))}
            finally:
                slots.release()

        return 200, review

    def combined_history(self, cluster, target, window, revision, grant, log_kind):
        def read(kind):
            try:
                return cluster.incident(kind, target, window)
            except (cluster_access.AccessError, AttributeError, KeyError, TypeError, ValueError):
                return None

        slots = self.server.review_slots
        if slots.acquire(blocking=False):
            try:
                with ThreadPoolExecutor(max_workers=1) as pool:
                    log_request = pool.submit(read, log_kind)
                    metrics = read('metrics')
                    log = log_request.result()
            finally:
                slots.release()
        else:
            log, metrics = read(log_kind), read('metrics')
        sources = {log_kind: log, 'metrics': metrics}
        history = {kind: value for kind, value in sources.items() if value is not None}
        if not history:
            raise cluster_access.AccessError('Historical logs and metrics are unavailable')
        return {'revision': revision, 'grantId': grant, **history,
                'errors': {kind: 'unavailable' for kind in sources if kind not in history}}

    def cluster_review(self, shared, grant, entry, cluster, query):
        self.review_resource, self.review_grant, self.review_target = shared, grant, entry
        return 200, lambda: self.read_cluster(entry, cluster, query)

    @staticmethod
    def read_cluster(entry, cluster, query):
        try:
            require(cluster.identity() == entry[0]['uid'], 409, 'Kubernetes cluster identity changed')
            return query(cluster)
        except (AttributeError, KeyError, TypeError, ValueError):
            raise cluster_access.AccessError('Kubernetes API returned invalid review data') from None

    @staticmethod
    def review_grant_valid(db, actor, shared, grant, entry):
        current = cluster_access.active_grant(db, shared, actor)
        return current and current['id'] == grant and cluster_access.eligible(db, shared) == entry

    @staticmethod
    def incident_scope_matches(target, scope):
        return target['namespace'] == scope['namespace'] and target.get('clusterUid', scope['uid']) == scope['uid']

    def supports_log_query(self, kind):
        header = 'X-Conch-Incident-Bundle-Log-Query' if kind == 'incidentBundle' else 'X-Conch-Incident-Log-Query'
        return self.headers.get(header) == '1'

    def document(self, row):
        data = json.loads(row['data'])
        if row['kind'] in ('incident', 'incidentBundle') and not self.supports_log_query(row['kind']):
            data.pop('logQuery', None)
        doc = {'id': row['id'], 'kind': row['kind'], 'name': row['name'], 'data': data, 'revision': row['revision'], 'updated': row['updated']}
        if 'space_id' in row.keys():
            doc['spaceId'] = row['space_id']
        return doc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--db', type=Path, required=True)
    commands = parser.add_subparsers(dest='command', required=True)
    init = commands.add_parser('init'); init.add_argument('--admin-name', required=True)
    reset = commands.add_parser('reset-token'); reset.add_argument('--admin-name', required=True)
    serve = commands.add_parser('serve'); serve.add_argument('--bind', default='127.0.0.1'); serve.add_argument('--port', type=int, default=7341)
    serve.add_argument('--cluster-config', type=Path, default=os.environ.get('CONCH_TEAM_CLUSTER_CONFIG'))
    args = parser.parse_args()
    os.umask(0o077)
    if args.command == 'init':
        print(initialize(args.db, args.admin_name))
    elif args.command == 'reset-token':
        require(args.db.is_file() and not args.db.is_symlink(), 500, 'Owned database required')
        with connect(args.db) as c:
            c.execute('BEGIN IMMEDIATE')
            member = c.execute("SELECT id FROM members WHERE name=? AND role='admin' AND active=1", (args.admin_name,)).fetchone()
            require(member is not None, 404, 'Active administrator not found')
            c.execute('DELETE FROM tokens WHERE member=?', (member['id'],))
            token = issue(c, member['id']); audit(c, member['id'], 'operator.reset', member['id'])
        print(token)
    else:
        require(args.db.is_file() and not args.db.is_symlink(), 500, 'Initialize an owned database first')
        with Service((args.bind, args.port), args.db, args.cluster_config) as service:
            try: service.serve_forever()
            except KeyboardInterrupt: pass


if __name__ == '__main__': main()
