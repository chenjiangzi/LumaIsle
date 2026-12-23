"""Generate the sRGB looks authored for LumaIsle 1.17. No camera profiles are used.

The seven camera-inspired interpretations use the public qualitative descriptions
as a creative brief. The separate negative/print paths use Jan Lohse's spectral
simulator. These are build tools only. Viewing an image needs none of the Python
dependencies. Axis order for storage: B, G, R, channel (R varies fastest).
"""
import numpy as np

# At fixed sRGB luma knots: output levels, shadow, highlight and midtone
# colour offsets (8-bit units), overall saturation and local hue treatment.
CAMERA = {
    "fuji-classic-chrome": (
        [6, 15, 43, 84, 129, 174, 211, 234, 249],
        [-6, 1, 4], [3, 2, -4], [0, 0, -1], .76, "chrome"),
    "fuji-classic-neg": (
        [11, 19, 39, 79, 134, 187, 224, 242, 251],
        [-9, 4, 3], [7, -3, 0], [1, 0, -3], .91, "neg"),
    "fuji-nostalgic-neg": (
        [12, 24, 56, 94, 135, 176, 210, 231, 248],
        [-3, 2, 5], [8, 3, -11], [5, 1, -6], .91, "amber"),
    "fuji-eterna": (
        [11, 26, 58, 92, 130, 168, 201, 224, 240],
        [-4, 1, 5], [4, 2, -5], [-1, 0, 1], .72, "cinema"),
    "fuji-reala-ace": (
        [4, 17, 46, 85, 132, 178, 212, 235, 252],
        [-2, 0, 2], [2, 1, -1], [1, 0, -1], .98, "reala"),
    "fuji-pro-neg-std": (
        [8, 26, 59, 98, 139, 179, 211, 233, 249],
        [1, 0, 1], [3, 1, -1], [2, 0, -1], .83, "std"),
    "fuji-pro-neg-hi": (
        [4, 15, 42, 83, 132, 181, 217, 239, 252],
        [-2, 0, 3], [3, 1, -2], [2, 0, -1], .91, "hi"),
}

# Spectral Film LUT, MIT. See the exact commit and license in THIRD_PARTY.md.
CINEMA = {
    "vision3-50d-2383": ("KODAK_5203", "KODAK_2383"),
    "vision3-250d-2383": ("KODAK_5207", "KODAK_2383"),
    "vision3-200t-2383": ("KODAK_5213", "KODAK_2383"),
    "vision3-500t-2383": ("KODAK_5219", "KODAK_2383"),
    "vision3-250d-2393": ("KODAK_5207", "KODAK_2393"),
    "vision3-500t-2393": ("KODAK_5219", "KODAK_2393"),
    "eterna-500-3513": ("FUJI_ETERNA_500", "FUJI_3513"),
}


def grid(size):
    axis = np.linspace(0., 1., size)
    return np.stack(np.meshgrid(axis, axis, axis, indexing="ij")[::-1], axis=-1)


def ramp(a, b, x):
    f = np.clip((x - a) / (b - a), 0., 1.)
    return f * f * (3 - 2 * f)


def limit_chroma(luma, residual):
    # Bring out-of-gamut colours to the gamut boundary along their original
    # hue direction. Avoid hard clipping three channels independently.
    lo = np.maximum(1e-9, -residual.min(axis=-1))
    hi = np.maximum(1e-9, residual.max(axis=-1))
    scale = np.minimum(1., np.minimum(luma / lo, (1 - luma) / hi))
    return np.clip(luma[..., None] + residual * scale[..., None], 0., 1.)


def camera_look(code, size):
    levels, shadows, highlights, mid, saturation, style = CAMERA[code]
    c = grid(size)
    r, g, b = np.moveaxis(c, -1, 0)
    weights = np.array([.2126, .7152, .0722])
    y = c @ weights
    mapped = np.interp(y * 255, [0, 20, 52, 88, 128, 170, 206, 232, 255], levels) / 255
    chroma = c - y[..., None]
    sat = np.ptp(c, axis=-1)
    # Continuous colour sectors. Never identify a person from a colour.
    green = ramp(.006, .18, g - r) * ramp(.005, .16, g - b)
    blue = ramp(.015, .24, b - r) * ramp(.01, .17, b - g)
    red = ramp(.015, .24, r - g) * ramp(.045, .23, r - b)
    warm = ramp(.015, .145, r - g) * ramp(.008, .115, g - b)
    warm *= 1 - ramp(.32, .55, sat)
    if style == "chrome":
        chroma *= (saturation + .085 * warm - .065 * green)[..., None]
        chroma += green[..., None] * [0, -.018, .034] + blue[..., None] * [-.034, .019, -.012]
        mapped -= .024 * blue + .018 * green
    elif style == "neg":
        chroma *= (saturation - .1 * green + .065 * red * (1 - warm))[..., None]
        chroma += green[..., None] * [-.054, -.006, .079]
        chroma += red[..., None] * [.021, .013, -.034] * (1 - .8 * warm[..., None])
        chroma += blue[..., None] * [-.035, .006, -.013]
        mapped -= .036 * green + .025 * blue
    elif style == "amber":
        chroma *= (saturation + .09 * (1 - ramp(.18, .56, y)))[..., None]
        chroma += green[..., None] * [.027, -.004, -.015]
        mapped -= .017 * blue
    elif style == "cinema":
        chroma *= (saturation + .09 * warm)[..., None]
        chroma += blue[..., None] * [-.018, .027, .003]
    elif style == "reala":
        chroma *= (saturation - .11 * ramp(.5, .9, sat))[..., None]
        mapped += .008 * green
    else:
        chroma *= (saturation - .065 * red + .07 * warm)[..., None]
        mapped += .014 * warm
    low, high = 1 - ramp(.03, .52, y), ramp(.47, .96, y)
    bias = (low[..., None] * shadows + high[..., None] * highlights +
            np.maximum(0., 1 - low - high)[..., None] * mid)
    bias *= (ramp(0., .12, y) * (1 - .75 * ramp(.90, 1., y)) * (1 - .42 * warm))[..., None]
    chroma += bias / 255.
    return limit_chroma(mapped, chroma - (chroma @ weights)[..., None])


def cinema_look(code, size):
    import spectral_film_lut as spectra
    from spectral_film_lut.film_spectral import FilmSpectral
    from spectral_film_lut.core.utils import create_lut

    stock, print_stock = CINEMA[code]
    negative = FilmSpectral(getattr(spectra, stock))
    positive = FilmSpectral(getattr(spectra, print_stock))
    # The photo has already been white-balanced for display. Reapplying the
    # negative's physical 3200 K setting here gives neutrals a heavy blue cast.
    table = create_lut(negative, positive, lut_size=size, cube=False,
                       input_colorspace="sRGB", output_gamut="Rec. 709", gamma_func="sRGB",
                       exp_kelvin=6500, projector_kelvin=6500, white_balance=2)
    # The simulator returns R,G,B axes. Compress the print curve for developed
    # photos to avoid a second heavy contrast curve and empty whites.
    c = np.asarray(table.transpose(2, 1, 0, 3), dtype=np.float64)
    weights = np.array([.2126, .7152, .0722])
    y = c @ weights
    # Blend display luminance rather than inverting a very flat print toe.
    # Slight numerical reversals at the floor must not become visible bands.
    mapped = .55 * y + .45 * (grid(size) @ weights)
    steps = np.arange(size)
    neutral = mapped[steps, steps, steps]
    if np.any(np.diff(neutral) <= 0.) or not np.isfinite(table).all():
        raise ValueError(f"Non-monotone print ramp for {code}")
    return limit_chroma(mapped, c - y[..., None])


def make(code, size):
    if code in CAMERA:
        return camera_look(code, size)
    if code in CINEMA:
        return cinema_look(code, size)
    raise ValueError(f"Unknown film look {code}")
