"""Read-only Kubernetes access through member-specific team grants."""
import json
from datetime import datetime, timedelta, timezone
import math
from http.client import HTTPException, HTTPSConnection
from pathlib import Path
from queue import Empty, Full, LifoQueue
import re
import secrets
import ssl
import time
from urllib.parse import urlencode, urlsplit


class AccessError(Exception):
    pass


LABEL = r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?'
IDENTIFIER = r'[0-9a-f]{32}'
UID = r'[A-Za-z0-9-]{1,128}'
REVIEW_LIMIT = 512 * 1024
LOG_BYTES = 65536
LOKI_ROWS = 200
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)
SERVICE = re.compile(rf'({LABEL})/({LABEL}):([1-9][0-9]{{0,4}})')


def service_path(source):
    service = SERVICE.fullmatch(source) if isinstance(source, str) else None
    if not service or int(service[3]) > 65535:
        raise ValueError('Invalid telemetry Service; expected namespace/service:port')
    namespace, name, port = service.groups()
    return f'/api/v1/namespaces/{namespace}/services/{name}:{port}/proxy'


def nanoseconds(stamp):
    delta = datetime.fromisoformat(stamp) - EPOCH
    return (delta.days * 86400 + delta.seconds) * 10**9 + delta.microseconds * 1000


def pod_metric(labels, since, suffix, counter=False):
    uid = labels['pod_uid']
    uid_labels = ('pod_uid', 'kubernetes_pod_uid', 'k8s_pod_uid')

    def cgroup(plain, systemd):
        return json.dumps(rf'.*/(pod{plain}|kubepods[^/]*-pod{systemd}\.slice)(/.*)?')

    scope = [f'{key}={json.dumps(labels[key])}' for key in ('namespace', 'pod')]
    scope.extend(['container!=""', 'container!="POD"'])
    scope.extend(f'{key}=~"|{uid}"' for key in uid_labels)
    original = cgroup(uid, uid.replace('-', '_'))
    any_pod = cgroup('[A-Za-z0-9-]+', '[A-Za-z0-9_]+')
    # Any reported UID must agree, including a recognized cgroup path.
    matchers = [f'id=~{original}', *(f'{key}="{uid}",id!~{any_pod}' for key in uid_labels)]
    samples = []
    for matcher in matchers:
        selector = 'container_' + suffix + '{' + ','.join([*scope, matcher]) + '}'
        samples.append(f'rate({selector}[5m])' if counter else
                       f'({selector} and (timestamp({selector}) >= {since:.9f}))')
    # Multiple scrapes and overlapping matchers may describe the same container.
    grouped = 'sum by (namespace,pod) (max by (namespace,pod,container,cpu) (' + ' or '.join(samples) + '))'
    return f'label_replace({grouped}, "pod_uid", "{uid}", "pod", ".+")'


def setup(db):
    db.execute('''CREATE TABLE IF NOT EXISTS cluster_grants(
        id TEXT PRIMARY KEY, resource TEXT NOT NULL REFERENCES resources(id), member TEXT NOT NULL REFERENCES members(id),
        issued_by TEXT NOT NULL REFERENCES members(id), expires INTEGER NOT NULL, revoked INTEGER NOT NULL DEFAULT 0,
        resource_revision INTEGER NOT NULL
    )''')
    db.execute('CREATE INDEX IF NOT EXISTS cluster_grants_resource ON cluster_grants(resource, revoked, expires)')
    db.execute('CREATE INDEX IF NOT EXISTS cluster_grants_member ON cluster_grants(member, revoked, expires)')


class Cluster:
    def __init__(self, entry):
        required = {'server', 'ca', 'tokenFile'}
        if not required <= entry.keys() or entry.keys() - required - {'loki', 'prometheus'}:
            raise ValueError('Invalid cluster broker configuration')
        self.telemetry = {key: service_path(entry[key]) for key in ('loki', 'prometheus') if key in entry}
        target = urlsplit(entry['server'])
        if (target.scheme != 'https' or not target.hostname or target.username is not None or target.password is not None
                or target.path not in ('', '/') or target.query or target.fragment):
            raise ValueError('Cluster broker requires an HTTPS API server origin')
        self.host, self.port = target.hostname, target.port
        self.token_file = Path(entry['tokenFile'])
        self.tls = ssl.create_default_context(cafile=entry['ca'])
        self.idle = LifoQueue(maxsize=1)

    def request(self, connection, path, token):
        connection.request('GET', path, headers={'Authorization': 'Bearer ' + token})
        with connection.getresponse() as response:
            if response.status == 404:
                raise AccessError('Kubernetes resource unavailable')
            if not 200 <= response.status < 300:
                raise AccessError('Kubernetes API denied the request or is unavailable')
            data = response.read(REVIEW_LIMIT + 1)
            if len(data) > REVIEW_LIMIT:
                raise AccessError('Kubernetes response exceeds review size limit')
            if response.length:
                raise AccessError('Kubernetes API returned an incomplete response')
            return data

    def get(self, path):
        connection = None
        try:
            with self.token_file.open() as file:
                token = file.read(16385).strip()
            if not re.fullmatch(r'[A-Za-z0-9._~-]{1,16384}', token):
                raise AccessError('Cluster broker credential is unavailable')
            try:
                cached, expires = self.idle.get_nowait()
                if time.monotonic() < expires:
                    connection = cached
                else:
                    cached.close()
            except Empty:
                pass
            if connection is not None:
                try:
                    data = self.request(connection, path, token)
                except (ConnectionResetError, BrokenPipeError):
                    # An API server may close an idle socket before the next read arrives.
                    connection.close()
                    connection = None
            if connection is None:
                connection = HTTPSConnection(self.host, self.port, timeout=5, context=self.tls)
                data = self.request(connection, path, token)
            if connection.sock is not None:
                try:
                    self.idle.put_nowait((connection, time.monotonic() + 5))
                    connection = None
                except Full:
                    pass
            return data
        except (OSError, ValueError, HTTPException):
            raise AccessError('Kubernetes API could not be reached') from None
        finally:
            if connection is not None:
                connection.close()

    def identity(self):
        metadata = json.loads(self.get('/api/v1/namespaces/kube-system'))['metadata']
        return metadata.get('uid') if metadata.get('name') == 'kube-system' else None

    def pods(self, namespace):
        body = json.loads(self.get(f'/api/v1/namespaces/{namespace}/pods?limit=200'))
        return {'items': [
            {'name': row['metadata']['name'], 'uid': row['metadata']['uid'], 'phase': row.get('status', {}).get('phase', ''),
             'containers': [entry['name'] for entry in row['spec'].get('containers', [])]}
            for row in body['items'] if row['metadata']['namespace'] == namespace
        ], 'limited': bool(body.get('metadata', {}).get('continue'))}

    def checked_pod(self, path, namespace, pod, uid, container):
        row = json.loads(self.get(path))
        metadata = row['metadata']
        if (metadata.get('uid') != uid or metadata.get('name') != pod or metadata.get('namespace') != namespace
                or not any(entry['name'] == container for key in ('containers', 'initContainers', 'ephemeralContainers')
                           for entry in row['spec'].get(key, []))):
            raise AccessError('Pod or container no longer matches this review')
        return row

    def logs(self, namespace, pod, uid, container, window=None, keyword='', previous=False):
        base = f'/api/v1/namespaces/{namespace}/pods/{pod}'
        params = {'timestamps': 'true', 'limitBytes': 65536, 'container': container}
        if window:
            params['sinceTime'] = window[0]
            if previous:
                params['previous'] = 'true'
        else:
            params['tailLines'] = 200
        self.checked_pod(base, namespace, pod, uid, container)
        data = self.get(base + '/log?' + urlencode(params))
        self.checked_pod(base, namespace, pod, uid, container)
        limited = len(data) >= 65536
        if window:
            start, end = map(datetime.fromisoformat, window)
            needle = keyword.lower()
            selected = []
            lines = data.decode('utf-8', errors='replace').split('\n')
            for index, line in enumerate(lines):
                if limited and index == len(lines) - 1:
                    break
                try:
                    timestamp, _, message = line.partition(' ')
                    stamp = datetime.fromisoformat(timestamp)
                    if stamp.tzinfo and start <= stamp < end and needle in message.lower():
                        selected.append(line + ('\n' if index < len(lines) - 1 else ''))
                except ValueError:
                    continue
            return {'text': ''.join(selected), 'limited': limited}
        return {'text': data.decode('utf-8', errors='replace'), 'limited': limited}

    def incident(self, kind, target, window):
        namespace, pod, uid, container = (target[key] for key in ('namespace', 'pod', 'uid', 'container'))
        filters = target.get('logQuery', {})
        keyword = filters.get('keyword', '')
        if kind in ('archive', 'metrics'):
            return self.incident_history(kind, namespace, pod, uid, container, window, keyword)
        if kind == 'logs':
            return self.logs(namespace, pod, uid, container, window, keyword, filters.get('previous', False))
        base = f'/api/v1/namespaces/{namespace}'
        row = self.checked_pod(f'{base}/pods/{pod}', namespace, pod, uid, container)
        if kind == 'details':
            status = row.get('status', {})
            return {'phase': status.get('phase', '')[:80], 'node': row['spec'].get('nodeName', '')[:253],
                    'created': row['metadata'].get('creationTimestamp', '')[:40]}
        query = urlencode({'fieldSelector': f'involvedObject.uid={uid}', 'limit': 50})
        events = json.loads(self.get(f'{base}/events?{query}'))
        items = [{
            'type': event.get('type', '')[:80], 'reason': event.get('reason', '')[:160], 'message': event.get('message', '')[:2000],
            'time': (event.get('lastTimestamp') or event.get('eventTime') or event['metadata'].get('creationTimestamp', ''))[:40],
        } for event in events['items'][:50] if event['involvedObject'].get('uid') == uid
            and event['involvedObject'].get('name') == pod and event['involvedObject'].get('namespace') == namespace
            and event['involvedObject'].get('kind') == 'Pod']
        return {'items': sorted(items, key=lambda item: item['time'], reverse=True), 'limited': bool(events.get('metadata', {}).get('continue'))}

    def incident_history(self, kind, namespace, pod, uid, container, window, keyword=''):
        source = self.telemetry.get('loki' if kind == 'archive' else 'prometheus')
        if not source:
            raise AccessError('Incident telemetry source is unavailable')
        labels = {'namespace': namespace, 'pod': pod, 'pod_uid': uid}
        if kind == 'archive':
            labels['container'] = container
            start, end = map(nanoseconds, window)
            query = '{' + ','.join(f'{key}="{value}"' for key, value in labels.items()) + '}'
            if keyword:
                literal = re.sub(r'([\\.^$|?*+()[\]{}])', r'\\\1', keyword)
                query += ' |~ ' + json.dumps('(?i)' + literal, ensure_ascii=False)
            params = urlencode({'query': query, 'start': start, 'end': end, 'limit': LOKI_ROWS, 'direction': 'backward'})
            response = json.loads(self.get(f'{source}/loki/api/v1/query_range?{params}'))
            if response['status'] != 'success' or response['data']['resultType'] != 'streams':
                raise AccessError('Invalid Loki query response')
            rows, count = [], 0
            needle = keyword.lower()
            for stream in response['data']['result']:
                if any(stream['stream'].get(key) != value for key, value in labels.items()):
                    continue
                count += len(stream['values'])
                for stamp, message in stream['values']:
                    ns = int(stamp)
                    if start <= ns < end and isinstance(message, str) and needle in message.lower():
                        rows.append((ns, message))
            remaining, output = LOG_BYTES, []
            for stamp, message in sorted(rows, reverse=True)[:LOKI_ROWS]:
                seconds, nanos = divmod(stamp, 10**9)
                time = (EPOCH + timedelta(seconds=seconds)).strftime('%Y-%m-%dT%H:%M:%S')
                line = f'{time}.{nanos:09d}Z {message}\n'
                size = len(line.encode())
                if size > remaining:
                    return {'text': ''.join(reversed(output)), 'limited': True}
                output.append(line)
                remaining -= size
            return {'text': ''.join(reversed(output)), 'limited': count >= LOKI_ROWS or bool(response.get('warnings'))}

        start, end = (nanoseconds(stamp) / 10**9 for stamp in window)
        step = max(1, math.ceil((end - start) / 249))
        expr = {
            'cpu': pod_metric(labels, start, 'cpu_usage_seconds_total', counter=True),
            'memory': pod_metric(labels, start, 'memory_working_set_bytes'),
        }
        output = {'start': start, 'end': end, 'step': step}
        for key, query in expr.items():
            params = urlencode({'query': query, 'start': window[0], 'end': window[1], 'step': step})
            response = json.loads(self.get(f'{source}/api/v1/query_range?{params}'))
            if response['status'] != 'success' or response['data']['resultType'] != 'matrix':
                raise AccessError('Invalid Prometheus query response')
            matrix = [series['values'] for series in response['data']['result']
                      if all(series['metric'].get(label) == value for label, value in labels.items())]
            if len(matrix) > 1 or (matrix and len(matrix[0]) > 250):
                raise AccessError('Unexpected metric series size')
            points = {}
            for stamp, value in next(iter(matrix), []):
                number = float(value)
                if type(stamp) in (int, float) and start <= stamp < end and math.isfinite(number) and number >= 0:
                    points[stamp] = number
            output[key] = sorted(points.items())
        if output['cpu'] or output['memory']:
            output['archivedPodUid'] = uid
        return output


def configured_clusters(path):
    if not path:
        return {}
    with Path(path).open() as file:
        entries = json.load(file)
    if not isinstance(entries, dict) or len(entries) > 64:
        raise ValueError('Invalid cluster broker configuration')
    result = {}
    for uid, value in entries.items():
        if not re.fullmatch(UID, uid):
            raise ValueError('Invalid broker cluster UID')
        result[uid] = Cluster(value)
    return result


def eligible(db, shared_id):
    row = db.execute("SELECT data, revision FROM resources WHERE id=? AND kind='cluster' AND deleted=0", (shared_id,)).fetchone()
    return (json.loads(row['data']), row['revision']) if row else None


def active_grant(db, shared_id, member):
    return db.execute('''SELECT g.id, g.member, g.expires FROM cluster_grants g JOIN resources r ON r.id=g.resource
        WHERE g.resource=? AND g.member=? AND g.revoked=0 AND g.expires>? AND g.resource_revision=r.revision
        ORDER BY g.expires DESC LIMIT 1''',
                      (shared_id, member, int(time.time()))).fetchone()


def create_grant(db, shared_id, revision, member, actor, minutes):
    existing = active_grant(db, shared_id, member)
    if existing:
        return dict(existing), False
    grant = {'id': secrets.token_hex(16), 'member': member, 'expires': int(time.time()) + minutes * 60}
    db.execute('INSERT INTO cluster_grants(id,resource,member,issued_by,expires,resource_revision) VALUES(?,?,?,?,?,?)',
               (grant['id'], shared_id, member, actor, grant['expires'], revision))
    return grant, True
