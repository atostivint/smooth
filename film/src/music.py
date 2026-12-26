# The edit of the music, and how loud it is from frame to frame for the little bars in the pill.
import numpy as np, soundfile as sf, subprocess
from scipy.signal import butter, sosfiltfilt

SR = 48000
BAR = 60 / 129 * 4
O = 0.066
raw = subprocess.run(
    ['ffmpeg', '-v', 'error', '-i', 'film/audio/kv-pool.mp3', '-ar', str(SR), '-ac', '2', '-f', 'f32le', '-'], capture_output=True
).stdout
x = np.frombuffer(raw, 'f4').reshape(-1, 2).astype('f8')
N = int(31.5 * SR)
y = np.zeros((N, 2))
X = int(0.010 * SR)
PRE = int(0.012 * SR)


def put(src0, src1, dst, head=True, tail=True):
    a = int(round((O + src0 * BAR) * SR)) - PRE
    b = int(round((O + src1 * BAR) * SR)) - PRE if src1 else len(x)
    d = int(round(dst * BAR * SR)) - PRE
    s = x[max(a - X // 2, 0) : min(b + X // 2, len(x))].copy()
    d -= X // 2
    if head:
        s[:X] *= np.sin(np.linspace(0, np.pi / 2, X))[:, None]
    if tail:
        s[-X:] *= np.cos(np.linspace(0, np.pi / 2, X))[:, None]
    if d < 0:
        s = s[-d:]
        d = 0
    n = min(len(s), N - d)
    y[d : d + n] += s[:n]


put(7, 16, 0, head=False)
put(30, 34, 9)
put(70, None, 13, tail=False)
f = int(0.02 * SR)
y[:f] *= np.linspace(0, 1, f)[:, None]
sf.write('film/audio/music.wav', y, SR, subtype='FLOAT')
m = y.mean(1)
hop = SR // 60
EDGES = [50, 120, 280, 700, 2000, 10000]
TILT = np.array([0, 4, 7, 9, 10], float)
FLOOR = 10 ** (-58 / 20)
SPAN = 32.0
dt = 1 / 60
bands = []
for lo, hi in zip(EDGES, EDGES[1:]):
    e = np.abs(sosfiltfilt(butter(3, [lo, hi], 'band', fs=SR, output='sos'), m))
    bands.append(e[: len(e) // hop * hop].reshape(-1, hop).max(1))
E = np.stack(bands, 1)
db = 20 * np.log10(np.maximum(E, 1e-6)) + TILT
env = np.zeros(E.shape[1])
ref = -30.0
O = np.zeros_like(E)
for i in range(len(E)):
    top = db[i].max()
    if top > ref:
        ref += (top - ref) * (1 - np.exp(-dt / 0.25))
    else:
        ref = max(ref - 3 * dt, top, -70.0)
    target = np.clip((db[i] - (ref - SPAN)) / SPAN, 0, 1)
    target[E[i] < FLOOR] = 0.0
    env = np.where(target > env, env + (target - env) * (1 - np.exp(-dt / 0.020)), env * np.exp(-dt / 0.13))
    env[env < 0.002] = 0.0
    O[i] = env
np.save('film/audio/levels.npy', O.astype('f4'))
L = [O[:, b] for b in range(O.shape[1])]
print(len(L[0]), np.stack(L, 1)[112:900:97].round(2))
on = lambda t: np.abs(m[int((t - 0.03) * SR) : int((t + 0.06) * SR)])
for n in (4, 8, 36, 44, 52, 56, 60):
    seg = on(n * 60 / 129)
    k = np.argmax(seg > 0.5 * seg.max())
    print('beat', n, 'onset at %+.1f ms' % ((k / SR - 0.03) * 1000), 'peak %.2f' % seg.max())
