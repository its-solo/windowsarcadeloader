// Monster Eye 5D: the scorpion boss's skin and head (MonsterEyeBoss.cs), after the cabinet video.
//
// The body keeps the medium scorpion's UVs: its normal map (sharedassets3:46) and creases with a
// pebbled hide added, sampled in 3D over the model so that it goes on across the UV seams. The
// head is generated: pieces, each a surface over a rectangle of the head's texture (a domed red
// shell with its groove and plates, two pale chelicerae over a red mouth, round cheek arms, jaw
// tips, a ribbed chin, rows of glowing eyes). The same pieces make the mesh and its textures.
//
// The small scorpions wear the medium one's map too: `small`, their own colours (SmallSkin).
//
// Texture rows: `bossskin:<head|body|small|first>:<diffuse|normal|specular|emissive>:<size>` (DXT, mipmaps).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;

public static partial class MonsterEyeRebuild
{
    /// A piece of the boss's head: a surface over (u, v), in the head's own axes (right, up,
    /// forward; 1 = half the head's width). `Twin`: also mirrored to the other side.
    sealed class HeadPiece
    {
        public string Name;
        public int Nu, Nv;
        public bool Twin;
        public double[] Rect; // u, v, width, height in the texture
        public Func<double, double, double[]> At;
    }

    const double BossHeadScale = 2.5;
    /// The head's tilt (degrees up): the face looks at the bus, the shell a low cap over it (1027 s).
    const double BossHeadTilt = 14;

    static double Smooth(double a, double b, double x) { x = Math.Max(0, Math.Min(1, (x - a) / (b - a))); return x * x * (3 - 2 * x); }

    static double Bell(double x, double width) { return Math.Exp(-x * x / (width * width)); }

    /// An ellipsoid about `c`, its poles along `axis` ("up", or towards another point).
    static Func<double, double, double[]> Ellipsoid(double[] c, double[] r)
    {
        return (u, v) =>
        {
            double a = (u - 0.5) * 2 * Math.PI, b = (0.003 + 0.994 * v - 0.5) * Math.PI; // u 0.5: the front
            return new[] { c[0] + r[0] * Math.Cos(b) * Math.Sin(a), c[1] + r[1] * Math.Sin(b), c[2] + r[2] * Math.Cos(b) * Math.Cos(a) };
        };
    }

    /// A tube along a smooth curve through `points`, its radius from `radii`.
    static Func<double, double, double[]> Tube(double[][] points, double[] radii)
    {
        int n = points.Length;
        Func<double, int, double> spline = (t, k) =>
        {
            double x = Math.Max(0, Math.Min(n - 1.0001, t * (n - 1))); int i = (int)x; x -= i;
            Func<int, double> p = j => { j = Math.Max(0, Math.Min(n - 1, j)); return k < 3 ? points[j][k] : radii[j]; };
            return 0.5 * (2 * p(i) + (p(i + 1) - p(i - 1)) * x + (2 * p(i - 1) - 5 * p(i) + 4 * p(i + 1) - p(i + 2)) * x * x + (3 * p(i) - p(i - 1) - 3 * p(i + 1) + p(i + 2)) * x * x * x);
        };
        return (u, v) =>
        {
            var c = new[] { spline(v, 0), spline(v, 1), spline(v, 2) };
            double e = 0.01, v0 = Math.Max(0, v - e), v1 = Math.Min(1, v + e);
            var d = new[] { spline(v1, 0) - spline(v0, 0), spline(v1, 1) - spline(v0, 1), spline(v1, 2) - spline(v0, 2) };
            d = Scale(d, 1 / Math.Max(1e-9, Len(d)));
            var side = Cross(d, Math.Abs(d[2]) < 0.9 ? new double[] { 0, 0, 1 } : new double[] { 0, 1, 0 }); side = Scale(side, 1 / Len(side));
            var other = Cross(d, side);
            double a = u * 2 * Math.PI, r = Math.Max(0.002, spline(v, 3));
            return Add(c, Add(Scale(side, r * Math.Cos(a)), Scale(other, r * Math.Sin(a))));
        };
    }

    static double[] P3(double x, double y, double z) { return new[] { x, y, z }; }

    static List<HeadPiece> HeadPieces()
    {
        var shell = Ellipsoid(P3(0, 0, 0), P3(1, 1, 1));
        Func<double, double, double[]> dome = (u, v) =>
        {
            var d = shell(u, v);
            // flat below, two lobes with a groove between, plates one behind the other
            double top = Math.Max(0, d[1]), front = Math.Max(0, d[2]);
            double lobe = 1 - 0.17 * Bell(d[0], 0.13) * Math.Min(1, top * 1.6 + 0.35 * front) + 0.05 * Bell(Math.Abs(d[0]) - 0.45, 0.3) * top;
            double x = 0.98 * d[0] * lobe, y = (d[1] > 0 ? 0.36 : 0.2) * d[1] * lobe, z = (d[2] > 0 ? 0.98 : 1.15) * d[2] * lobe;
            double q = Math.Sqrt(0.75 * x * x + (z - 0.85) * (z - 0.85) + 0.7 * y * y), s = (q - 0.42) / 0.34, f = s - Math.Floor(s);
            double plate = s < 0 ? 0 : (1 - f) * Smooth(0, 0.10, f) * 0.10 * Smooth(-0.1, 0.25, d[1]);
            // the brow comes down between the eyes, and at the temples
            double brow = -0.13 * Smooth(0.35, 0.9, d[2]) * Bell(d[0], 0.42) - 0.10 * Smooth(0.62, 0.95, Math.Abs(d[0]));
            return P3(x * (1 + plate), 0.27 + y * (1 + 2 * plate) + brow, -0.05 + z * (1 + plate));
        };
        Func<double, double, double[]> face = Ellipsoid(P3(0, -0.06, 0.0), P3(0.86, 0.60, 0.84));
        Func<double, double, double[]> mouth = (u, v) =>
        {
            var p = Ellipsoid(P3(0, -0.44, 0.46), P3(0.44, 0.40, 0.40))(u, v);
            double fold = 0.035 * Math.Sin(p[0] * 34 + 3 * Math.Sin(p[1] * 9)); // folds running down
            return P3(p[0], p[1], p[2] + fold);
        };
        Func<double, double, double[]> chin = (u, v) =>
        {
            var p = Ellipsoid(P3(0, -0.74, 0.05), P3(0.86, 0.56, 0.72))(u, v);
            double rib = 1 + 0.06 * Math.Sin(p[1] * 30 - 5 * p[0] * p[0]); // folds curling up at the ends, a grin
            return P3(p[0] * rib, p[1], 0.05 + (p[2] - 0.05) * rib);
        };
        // a chelicera: broad and round above, narrowing to a fang
        Func<double, double, double[]> chelicera = Tube(new[] { P3(0.20, 0.00, 0.60), P3(0.21, -0.02, 0.78), P3(0.215, -0.14, 0.89), P3(0.20, -0.30, 0.90), P3(0.17, -0.45, 0.87), P3(0.14, -0.58, 0.82) },
            new[] { 0.09, 0.145, 0.155, 0.12, 0.055, 0.004 });
        Func<double, double, double[]> arm = Tube(new[] { P3(0.52, -0.40, 0.25), P3(0.68, -0.22, 0.48), P3(0.80, -0.16, 0.64), P3(0.87, -0.24, 0.76), P3(0.87, -0.32, 0.80) },
            new[] { 0.14, 0.18, 0.185, 0.165, 0.02 });
        Func<double, double, double[]> knob = Tube(new[] { P3(0.88, -0.12, 0.72), P3(0.88, -0.21, 0.80), P3(0.85, -0.34, 0.87), P3(0.77, -0.45, 0.89), P3(0.66, -0.53, 0.86), P3(0.55, -0.57, 0.80) },
            new[] { 0.01, 0.155, 0.18, 0.155, 0.10, 0.01 });
        Func<double, double, double[]> rim = Tube(new[] { P3(0.62, 0.30, 0.66), P3(0.84, 0.28, 0.46), P3(1.02, 0.10, 0.22), P3(1.03, -0.22, 0.16), P3(0.98, -0.60, 0.26), P3(0.84, -0.95, 0.42), P3(0.58, -1.12, 0.52) },
            new[] { 0.01, 0.055, 0.085, 0.09, 0.085, 0.07, 0.01 });
        Func<double, double, double[]> jaw = Tube(new[] { P3(0.42, -0.92, 0.55), P3(0.44, -0.82, 0.70), P3(0.40, -0.66, 0.80), P3(0.31, -0.50, 0.86), P3(0.24, -0.38, 0.88) }, new[] { 0.10, 0.155, 0.12, 0.06, 0.004 });
        Func<double, double, double[]> tooth = Tube(new[] { P3(0.44, -0.96, 0.54), P3(0.46, -1.08, 0.66), P3(0.42, -1.22, 0.76), P3(0.34, -1.36, 0.82) }, new[] { 0.09, 0.10, 0.06, 0.004 });
        Func<double, double, double[]> neck = (u, v) =>
        {
            var p = Tube(new[] { P3(0, -0.30, -0.10), P3(0, -0.22, -0.60), P3(0, -0.12, -1.10), P3(0, -0.10, -1.60) }, new[] { 0.70, 0.78, 0.76, 0.66 })(u, v);
            double rib = 1 + 0.05 * Math.Abs(Math.Sin(v * 15));
            return P3(p[0] * rib, -0.2 + (p[1] + 0.2) * rib, p[2]);
        };
        var list = new List<HeadPiece>
        {
            new HeadPiece { Name = "shell", Nu = 112, Nv = 56, At = dome, Rect = new[] { 0, 0, 1, 0.4 } },
            new HeadPiece { Name = "face", Nu = 32, Nv = 20, At = face, Rect = new[] { 0, 0.4, 0.5, 0.2 } },
            new HeadPiece { Name = "mouth", Nu = 48, Nv = 20, At = mouth, Rect = new[] { 0.5, 0.4, 0.25, 0.2 } },
            new HeadPiece { Name = "chin", Nu = 40, Nv = 36, At = chin, Rect = new[] { 0.75, 0.4, 0.25, 0.2 } },
            new HeadPiece { Name = "chelicera", Nu = 20, Nv = 24, Twin = true, At = chelicera, Rect = new[] { 0, 0.6, 0.25, 0.4 } },
            new HeadPiece { Name = "arm", Nu = 20, Nv = 18, Twin = true, At = arm, Rect = new[] { 0.25, 0.6, 0.25, 0.2 } },
            new HeadPiece { Name = "knob", Nu = 20, Nv = 20, Twin = true, At = knob, Rect = new[] { 0.25, 0.8, 0.25, 0.2 } },
            new HeadPiece { Name = "rim", Nu = 12, Nv = 28, Twin = true, At = rim, Rect = new[] { 0.5, 0.6, 0.25, 0.2 } },
            new HeadPiece { Name = "jaw", Nu = 14, Nv = 16, Twin = true, At = jaw, Rect = new[] { 0.5, 0.8, 0.25, 0.2 } },
            new HeadPiece { Name = "tooth", Nu = 12, Nv = 12, Twin = true, At = tooth, Rect = new[] { 0.5, 0.8, 0.25, 0.2 } },
            new HeadPiece { Name = "neck", Nu = 32, Nv = 24, At = neck, Rect = new[] { 0.75, 0.6, 0.25, 0.2 } },
        };
        var eyes = new[] { P3(0.47, 0.075, 0.70), P3(0.59, 0.09, 0.615), P3(0.69, 0.10, 0.51) }; var size = new[] { 0.050, 0.038, 0.034 };
        for (int i = 0; i < 3; i++)
            list.Add(new HeadPiece { Name = "eye", Nu = 12, Nv = 8, Twin = true, At = Ellipsoid(eyes[i], P3(1.25 * size[i], 0.8 * size[i], size[i])), Rect = new[] { 0.75, 0.8, 0.125, 0.125 } });
        return list;
    }

    /// The head's mesh, about `centre` (world), added to the boss's: `bone(name)` its bones there.
    static void AddHead(double[] centre, Func<string, int> bone, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int[]> skinIndex, List<float[]> skinWeight, List<int> tris)
    {
        const double inset = 0.004;
        foreach (var piece in HeadPieces())
            for (int side = 1; side >= (piece.Twin ? -1 : 1); side -= 2)
            {
                int first = verts.Count, own = bone(piece.Name == "jaw" || piece.Name == "tooth" ? (side > 0 ? "right" : "left") : "head");
                double lean = piece.Name == "neck" ? 0 : BossHeadTilt * Math.PI / 180; var tilt = new[] { Math.Cos(lean), Math.Sin(lean) };
                Func<double, double, double[]> at = (u, v) => { var p = piece.At(u, v); return new[] { side * p[0], p[1] * tilt[0] + p[2] * tilt[1], p[2] * tilt[0] - p[1] * tilt[1] }; };
                double turn = 0; var n = new List<double[]>();
                var mid = new double[3];
                for (int j = 0; j <= 8; j++) for (int i = 0; i < 8; i++) mid = Add(mid, Scale(at(i / 8.0, j / 8.0), 1 / 72.0));
                for (int j = 0; j <= piece.Nv; j++)
                    for (int i = 0; i <= piece.Nu; i++)
                    {
                        double u = (double)i / piece.Nu, v = (double)j / piece.Nv, e = 0.004, vm = Math.Max(0.01, Math.Min(0.99, v));
                        var c = Cross(Sub(at(u + e, vm), at(u - e, vm)), Sub(at(u, vm + e), at(u, vm - e)));
                        c = Scale(c, 1 / Math.Max(1e-12, Len(c))); n.Add(c);
                        turn += Dot(c, Sub(at(u, v), mid));
                        verts.Add(Add(centre, Scale(at(u, v), BossHeadScale)));
                        uvs.Add(new[] { (float)(piece.Rect[0] + inset + (piece.Rect[2] - 2 * inset) * u), (float)(piece.Rect[1] + inset + (piece.Rect[3] - 2 * inset) * v) });
                        skinIndex.Add(new[] { own, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                    }
                normals.AddRange(n.Select(c => Scale(c, turn < 0 ? -1 : 1)));
                int w = piece.Nu + 1;
                for (int j = 0; j < piece.Nv; j++)
                    for (int i = 0; i < piece.Nu; i++)
                    {
                        int a = first + j * w + i;
                        tris.AddRange(turn > 0 ? new[] { a, a + 1, a + w, a + 1, a + w + 1, a + w } : new[] { a, a + w, a + 1, a + 1, a + w, a + w + 1 });
                    }
            }
    }

    /// Each vertex's tangent along its texture's u (w: the side its v lies on).
    static List<double[]> UvTangents(List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int> tris)
    {
        var du = verts.Select(v => new double[3]).ToArray(); var dv = verts.Select(v => new double[3]).ToArray();
        for (int t = 0; t < tris.Count; t += 3)
        {
            int a = tris[t], b = tris[t + 1], c = tris[t + 2];
            var e1 = Sub(verts[b], verts[a]); var e2 = Sub(verts[c], verts[a]);
            double u1 = uvs[b][0] - uvs[a][0], v1 = uvs[b][1] - uvs[a][1], u2 = uvs[c][0] - uvs[a][0], v2 = uvs[c][1] - uvs[a][1], det = u1 * v2 - u2 * v1;
            if (Math.Abs(det) < 1e-14) continue;
            var tu = Scale(Sub(Scale(e1, v2), Scale(e2, v1)), 1 / det); var tv = Scale(Sub(Scale(e2, u1), Scale(e1, u2)), 1 / det);
            double area = Len(Cross(e1, e2));
            tu = Scale(tu, area / Math.Max(1e-12, Len(tu))); tv = Scale(tv, area / Math.Max(1e-12, Len(tv)));
            foreach (int i in new[] { a, b, c }) { du[i] = Add(du[i], tu); dv[i] = Add(dv[i], tv); }
        }
        var outp = new List<double[]>();
        for (int i = 0; i < verts.Count; i++)
        {
            var n = normals[i];
            var t = Sub(du[i], Scale(n, Dot(n, du[i])));
            if (Len(t) < 1e-9) t = Math.Abs(n[1]) < 0.9 ? Cross(n, new double[] { 0, 1, 0 }) : Cross(n, new double[] { 1, 0, 0 });
            t = Scale(t, 1 / Len(t));
            outp.Add(new[] { t[0], t[1], t[2], Dot(Cross(n, t), dv[i]) < 0 ? -1 : 1 });
        }
        return outp;
    }

    // ---- the textures

    static uint Hash3(int x, int y, int z)
    {
        unchecked { uint h = (uint)(x * 374761393 + y * 668265263 + z * 1274126177); h = (h ^ (h >> 13)) * 1274126177; return h ^ (h >> 16); }
    }

    /// Pebbles: 0 in the creases between them, 1 on top; `id` the pebble's own number (0-1).
    static double Pebble(double x, double y, double z, out double id)
    {
        int cx = (int)Math.Floor(x), cy = (int)Math.Floor(y), cz = (int)Math.Floor(z);
        double f1 = 9, f2 = 9; id = 0;
        for (int i = -1; i <= 1; i++)
            for (int j = -1; j <= 1; j++)
                for (int k = -1; k <= 1; k++)
                {
                    uint h = Hash3(cx + i, cy + j, cz + k);
                    double dx = cx + i + (h & 1023) / 1023.0 - x, dy = cy + j + ((h >> 10) & 1023) / 1023.0 - y, dz = cz + k + ((h >> 20) & 1023) / 1023.0 - z, q = dx * dx + dy * dy + dz * dz;
                    if (q < f1) { f2 = f1; f1 = q; id = (h % 997) / 997.0; } else if (q < f2) f2 = q;
                }
        f1 = Math.Sqrt(f1); f2 = Math.Sqrt(f2);
        return Smooth(0, 0.45, f2 - f1) * (1 - 0.35 * f1);
    }

    static double Noise3(double x, double y, double z)
    {
        int x0 = (int)Math.Floor(x), y0 = (int)Math.Floor(y), z0 = (int)Math.Floor(z);
        double u = Smooth(0, 1, x - x0), v = Smooth(0, 1, y - y0), w = Smooth(0, 1, z - z0), sum = 0;
        for (int i = 0; i < 8; i++)
            sum += (Hash3(x0 + (i & 1), y0 + ((i >> 1) & 1), z0 + (i >> 2)) & 0xFFFF) / 65535.0 * ((i & 1) == 1 ? u : 1 - u) * (((i >> 1) & 1) == 1 ? v : 1 - v) * ((i >> 2) == 1 ? w : 1 - w);
        return sum;
    }

    static double[] Hex(string s) { var c = Rgb(s); return new double[] { c[0], c[1], c[2] }; }

    static double[] HideMix(double[] a, double[] b, double t) { t = Math.Max(0, Math.Min(1, t)); return new[] { a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t }; }

    /// A piece's colour at a point: `h` the pebble's height, `id` its number, `v` along the piece.
    static double[] HeadColour(string piece, double[] p, double v, double h, double id, out double glow)
    {
        glow = 0;
        double patch = Noise3(p[0] * 3 + 7, p[1] * 3, p[2] * 3), fine = Noise3(p[0] * 9, p[1] * 9 + 5, p[2] * 9);
        double[] low, top;
        switch (piece)
        {
            case "shell":
                low = HideMix(Hex("5A0C08"), Hex("2A0A0A"), 1.6 * patch - 0.3); top = HideMix(Hex("FF6426"), Hex("7A2012"), 2.2 * fine - 0.6);
                if (id > 0.9) top = HideMix(top, Hex("F0A050"), 0.7);
                double groove = Bell(p[0], 0.045) * Smooth(0.2, 0.4, p[1]); low = HideMix(low, Hex("120406"), groove); top = HideMix(top, Hex("2A0A0A"), groove);
                double under = Smooth(0.27, 0.16, p[1]); // below the brow: black
                low = HideMix(low, Hex("0C0608"), under); top = HideMix(top, Hex("2E1A18"), under);
                double edge = Smooth(0.72, 0.98, Math.Abs(p[0])) * (1 - under); low = HideMix(low, Hex("5A2A22"), edge); top = HideMix(top, Hex("E0A488"), 0.75 * edge);
                break;
            case "face": low = Hex("0E0809"); top = HideMix(Hex("4A2A22"), Hex("2A1C20"), fine * 1.4); break;
            case "mouth": low = Hex("5A0406"); top = HideMix(Hex("FF2418"), Hex("A01010"), fine * 1.5 - 0.2); break;
            case "chin": low = HideMix(Hex("1A0A0A"), Hex("4A1410"), patch); top = HideMix(Hex("9A2C18"), Hex("D89468"), fine); break;
            case "chelicera":
                low = HideMix(Hex("4A1808"), Hex("5A3418"), v); top = HideMix(Hex("E8B840"), Hex("FFEC80"), Smooth(0.2, 0.5, v)); top = HideMix(top, Hex("F4E8A0"), Smooth(0.55, 0.85, v)); // (yellower than they show: the head's Tone)
                double root = Smooth(0.22, 0.05, v); low = HideMix(low, Hex("3A0808"), root); top = HideMix(top, Hex("8A2410"), root);
                break;
            case "arm": low = Hex("0E0C12"); top = HideMix(Hex("5C5A68"), Hex("B0A8A8"), id * 1.2 - 0.3); break;
            case "knob": low = HideMix(Hex("3A1008"), Hex("5A2408"), v); top = HideMix(Hex("D07020"), Hex("FFD860"), Smooth(0.25, 0.7, v)); break;
            case "rim": low = Hex("2A100E"); top = HideMix(Hex("9A6048"), Hex("E0B898"), fine); break;
            case "jaw": low = HideMix(Hex("3A100A"), Hex("6A4028"), v); top = HideMix(Hex("E0A840"), Hex("F8E8A8"), Smooth(0.3, 0.9, v)); break;
            case "neck": low = Hex("0E090B"); top = HideMix(Hex("4E3A38"), Hex("8A6A5A"), id * 1.3 - 0.4); break;
            default: glow = 1; return Hex("FF4A18");
        }
        return HideMix(low, top, Math.Pow(h, 1.2) * (0.65 + 0.5 * fine));
    }

    sealed class BossSkin { public double Deep = 0.6, Mirror = 40, MirrorTop = 90; public double[] Tone; public byte Fill; public byte[] Diffuse, Normal, Specular, Emissive; }

    static readonly Dictionary<string, BossSkin> BossSkins = new Dictionary<string, BossSkin>();

    static byte[] BossSkinTexture(string folder, string spec, string name)
    {
        var f = spec.Split(':'); int size = int.Parse(f[2]);
        BossSkin skin;
        if (!BossSkins.TryGetValue(folder + f[0], out skin))
            BossSkins[folder + f[0]] = skin = f[0] == "head" ? HeadSkin(2048) : f[0] == "small" ? SmallSkin(folder, 2048) : f[0] == "first" ? FirstSkin(folder, 2048) : BodySkin(folder, 2048);
        var px = f[1] == "diffuse" ? skin.Diffuse : f[1] == "normal" ? skin.Normal : f[1] == "specular" ? skin.Specular : skin.Emissive;
        for (int s = 2048; s > size; s /= 2) px = Half(px, s);
        return DxtTexture(name, size, px, f[1] == "normal" || f[1] == "emissive");
    }

    static byte[] Half(byte[] px, int size)
    {
        int n = size / 2; var o = new byte[n * n * 4];
        for (int y = 0; y < n; y++) for (int x = 0; x < n; x++) for (int k = 0; k < 4; k++)
            o[(y * n + x) * 4 + k] = (byte)((px[(2 * y * size + 2 * x) * 4 + k] + px[(2 * y * size + 2 * x + 1) * 4 + k] + px[((2 * y + 1) * size + 2 * x) * 4 + k] + px[((2 * y + 1) * size + 2 * x + 1) * 4 + k] + 2) / 4);
        return o;
    }

    static byte Byte(double v) { return (byte)Math.Max(0, Math.Min(255, Math.Round(v))); }

    /// A texel's normal (x in alpha, y in green, as Unity's DXT5nm), colour, gloss and glow.
    static void Texel(BossSkin s, int i, double[] rgb, double nx, double ny, double gloss, double glow)
    {
        // as dark as the first big scorpion's skin (sharedassets3:47), its dark tones darker still
        if (glow == 0) { double k0 = Math.Pow(Math.Max(rgb[0], Math.Max(rgb[1], rgb[2])) / 255, s.Deep); rgb = new[] { rgb[0] * s.Tone[0] * k0, rgb[1] * s.Tone[1] * k0, rgb[2] * s.Tone[2] * k0 }; }
        double l = Math.Sqrt(nx * nx + ny * ny); if (l > 0.92) { nx *= 0.92 / l; ny *= 0.92 / l; }
        i *= 4;
        for (int k = 0; k < 3; k++) s.Diffuse[i + k] = Byte(rgb[k]);
        s.Diffuse[i + 3] = 255;
        s.Normal[i] = 255; s.Normal[i + 1] = Byte(127.5 + 127.5 * ny); s.Normal[i + 2] = 255; s.Normal[i + 3] = Byte(127.5 + 127.5 * nx);
        // reflectivity, the highlight's sharpness, its brightness (the shader's R, G, B): the first
        // big scorpion's (sharedassets3:39: 82-90, 179-200, 132-255), a wet black hide; less
        // reflective in the creases, or the grey surroundings wash its colours out
        s.Specular[i] = Byte(s.Mirror + s.MirrorTop * gloss); s.Specular[i + 1] = Byte(178 + 40 * gloss); s.Specular[i + 2] = Byte(110 + 260 * gloss); s.Specular[i + 3] = 255;
        // no glow: a little of its own colour, the light the cabinet's boss has in the shade (alpha times ten)
        if (glow == 0) { for (int k = 0; k < 3; k++) s.Emissive[i + k] = Byte(rgb[k]); s.Emissive[i + 3] = s.Fill; return; }
        s.Emissive[i] = Byte(255 * glow); s.Emissive[i + 1] = Byte(40 * glow); s.Emissive[i + 2] = Byte(8 * glow); s.Emissive[i + 3] = Byte(22 * glow);
    }

    static BossSkin NewSkin(int size) { int n = size * size * 4; return new BossSkin { Diffuse = new byte[n], Normal = new byte[n], Specular = new byte[n], Emissive = new byte[n] }; }

    static BossSkin HeadSkin(int size)
    {
        var s = NewSkin(size); s.Fill = 4; s.Deep = 0.45; s.Tone = new[] { 1.0, 0.62, 0.48 };
        for (int i = 0; i < size * size; i++) Texel(s, i, Hex("201010"), 0, 0, 0, 0);
        const double inset = 0.004;
        foreach (var piece in HeadPieces().GroupBy(p => p.Name == "tooth" ? "jaw" : p.Name).Select(g => g.First()))
        {
            int x0 = (int)(piece.Rect[0] * size), y0 = (int)(piece.Rect[1] * size), w = (int)(piece.Rect[2] * size), h = (int)(piece.Rect[3] * size);
            double cell = piece.Name == "shell" ? 0.03 : piece.Name == "neck" || piece.Name == "arm" ? 0.05 : piece.Name == "mouth" ? 0.07 : piece.Name == "chelicera" || piece.Name == "jaw" ? 0.022 : 0.028;
            double depth = piece.Name == "eye" ? 0 : piece.Name == "mouth" ? 0.4 : 0.28;
            var pos = new double[(w + 1) * (h + 1)][]; var height = new double[pos.Length]; var ids = new double[pos.Length];
            Parallel.For(0, h + 1, y =>
            {
                for (int x = 0; x <= w; x++)
                {
                    double u = Math.Max(0, Math.Min(1, ((x + 0.5) / size - inset) / (piece.Rect[2] - 2 * inset))), v = Math.Max(0, Math.Min(1, ((y + 0.5) / size - inset) / (piece.Rect[3] - 2 * inset)));
                    var p = piece.At(u, v); int i = y * (w + 1) + x; double id, id2;
                    pos[i] = p;
                    height[i] = 0.72 * Pebble(p[0] / cell, p[1] / cell, p[2] / cell, out id) + 0.28 * Pebble(p[0] / cell * 2.3 + 9, p[1] / cell * 2.3, p[2] / cell * 2.3, out id2); ids[i] = id;
                }
            });
            Parallel.For(0, h, y =>
            {
                for (int x = 0; x < w; x++)
                {
                    int i = y * (w + 1) + x; double glow, v = Math.Max(0, Math.Min(1, ((y + 0.5) / size - inset) / (piece.Rect[3] - 2 * inset)));
                    var rgb = HeadColour(piece.Name, pos[i], v, height[i], ids[i], out glow);
                    double lu = Math.Max(cell * 0.03, Len(Sub(pos[i + 1], pos[i]))), lv = Math.Max(cell * 0.03, Len(Sub(pos[i + w + 1], pos[i])));
                    Texel(s, (y0 + y) * size + x0 + x, rgb, -depth * cell * (height[i + 1] - height[i]) / lu, -depth * cell * (height[i + w + 1] - height[i]) / lv,
                        (piece.Name == "mouth" ? 0.9 : 0.7) * height[i] + 0.1, glow);
                }
            });
        }
        return s;
    }

    /// The body's: the medium scorpion's map read through its mesh.
    static BossSkin BodySkin(string folder, int size)
    {
        var s = NewSkin(size); s.Fill = 2; s.Tone = new[] { 0.62, 0.54, 0.54 };
        byte[] colour, normal; float[][] pos; float[] up; short[] bone;
        MediumMap(folder, size, out colour, out normal, out pos, out up, out bone);
        const double cell = 0.0165, depth = 0.3;
        var height = new double[size * size]; var ids = new double[size * size];
        Parallel.For(0, size * size, i =>
        {
            if (pos[i] == null) return;
            double id, id2; var p = pos[i];
            height[i] = 0.7 * Pebble(p[0] / cell, p[1] / cell, p[2] / cell, out id) + 0.3 * Pebble(p[0] / cell * 2.4 + 5, p[1] / cell * 2.4, p[2] / cell * 2.4, out id2); ids[i] = id;
        });
        Parallel.For(0, size, y =>
        {
            for (int x = 0; x < size; x++)
            {
                int i = y * size + x, o = i * 4;
                if (pos[i] == null) { Texel(s, i, Hex("181216"), 0, 0, 0, 0); continue; }
                var p = pos[i]; string b = MediumBones[bone[i]];
                double r = colour[o], g = colour[o + 1], bl = colour[o + 2], warm = Smooth(0, 60, r - bl), lum = (0.3 * r + 0.59 * g + 0.11 * bl) / 255;
                double line = warm * Smooth(0.03, 0.30, lum) + (1 - warm) * Smooth(0.0, 0.07, lum); // the map's own creases
                double patch = Noise3(p[0] * 9, p[1] * 9 + 3, p[2] * 9), fine = Noise3(p[0] * 26, p[1] * 26, p[2] * 26 + 8);
                bool leg = b.Contains("Leg"), claw = b.StartsWith("Pinscer"), palm = b.EndsWith("ArmPalm") || b.Contains("PalmBone"), tail = b.StartsWith("Tail");
                double under = Math.Max(0.75 * warm, Smooth(0.0, -0.7, up[i]) * (tail ? 0.3 : 0.7));
                if (b.EndsWith("Ankle")) under = Math.Max(under, 0.85);
                var low = HideMix(Hex("080C12"), Hex("1C1014"), patch); var top = HideMix(Hex("56607A"), Hex("A8A0AC"), ids[i] * 1.6 - 0.5 + 0.5 * (fine - 0.5));
                double red = Smooth(0.5, 0.72, patch) * (leg ? 0.35 : palm ? 0.9 : tail ? 0.25 : 0.7);
                top = HideMix(top, HideMix(Hex("B03418"), Hex("6A2018"), fine), red);
                low = HideMix(low, Hex("4A3230"), under); top = HideMix(top, HideMix(Hex("E0C8B4"), Hex("A88C88"), fine * 1.3 - 0.15), under);
                if (claw) { low = Hex("2A0E0C"); top = HideMix(Hex("8A3A24"), Hex("E8CDB8"), warm * Smooth(0.1, 0.45, lum) + 0.3 * fine); }
                if (b == "Tail10" || b == "Tail9") { low = HideMix(low, Hex("3A0C08"), 0.6); top = HideMix(top, Hex("A03C1C"), 0.55 * warm + 0.2); }
                double k = Math.Pow(height[i], 0.85) * (0.55 + 0.6 * line);
                var rgb = Scale(HideMix(low, top, k), 0.45 + 0.6 * line);
                int ix = y * size + (x + 1) % size, iy = ((y + 1) % size) * size + x; double nx = 0, ny = 0;
                if (pos[ix] != null) nx = -depth * cell * (height[ix] - height[i]) / Math.Max(cell * 0.03, Dist(pos[ix], p));
                if (pos[iy] != null) ny = -depth * cell * (height[iy] - height[i]) / Math.Max(cell * 0.03, Dist(pos[iy], p));
                Texel(s, i, rgb, nx + normal[o + 3] / 127.5 - 1, ny + normal[o + 1] / 127.5 - 1, 0.45 * height[i] * line + 0.05, 0);
            }
        });
        return s;
    }

    /// The medium scorpion's colour and normal maps (sharedassets3:47, 46) and, per texel, its
    /// mesh's point (null outside), its normal's height and its bone.
    static void MediumMap(string folder, int size, out byte[] colour, out byte[] normal, out float[][] pos, out float[] up, out short[] bone)
    {
        int w, h;
        colour = DecodeTexture(folder, "sharedassets3.assets", 47, out w, out h);
        normal = DecodeTexture(folder, "sharedassets3.assets", 46, out w, out h);
        if (w != size || h != size) throw new InvalidDataException("sharedassets3:47: " + w + "x" + h);
        var d = SerializedFile.Read(Path.Combine(folder, "sharedassets3.assets")).Objects.Single(o => o.PathId == 54 && o.ClassId == MeshClass).Data;
        var src = ReadPlainMesh(d, "sharedassets3:54"); var main = MediumMainBones(d, src.Pos.Count);
        pos = new float[size * size][]; up = new float[size * size]; bone = new short[size * size];
        for (int t = 0; t < src.Tris.Count; t += 3)
        {
            int a = src.Tris[t], b = src.Tris[t + 1], c = src.Tris[t + 2];
            double ax = src.Uv[a][0] * size, ay = src.Uv[a][1] * size, bx = src.Uv[b][0] * size, by = src.Uv[b][1] * size, cx = src.Uv[c][0] * size, cy = src.Uv[c][1] * size, det = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay);
            if (Math.Abs(det) < 1e-9) continue;
            // (2 texels over the edge: no seam once filtered)
            double m = 2 * Math.Max(Math.Max(Math.Sqrt((bx - ax) * (bx - ax) + (by - ay) * (by - ay)), Math.Sqrt((cx - ax) * (cx - ax) + (cy - ay) * (cy - ay))), 1) / Math.Abs(det); m = Math.Min(m, 0.5);
            for (int y = (int)Math.Floor(Math.Min(ay, Math.Min(by, cy)) - 2); y <= Math.Max(ay, Math.Max(by, cy)) + 2; y++)
                for (int x = (int)Math.Floor(Math.Min(ax, Math.Min(bx, cx)) - 2); x <= Math.Max(ax, Math.Max(bx, cx)) + 2; x++)
                {
                    double px = x + 0.5 - ax, py = y + 0.5 - ay, wb = (px * (cy - ay) - (cx - ax) * py) / det, wc = ((bx - ax) * py - px * (by - ay)) / det, wa = 1 - wb - wc, least = Math.Min(wa, Math.Min(wb, wc));
                    if (least < -m) continue;
                    int i = ((y % size + size) % size) * size + (x % size + size) % size;
                    if (pos[i] != null && least < 0) continue;
                    pos[i] = Enumerable.Range(0, 3).Select(k => (float)(wa * src.Pos[a][k] + wb * src.Pos[b][k] + wc * src.Pos[c][k])).ToArray();
                    up[i] = (float)(wa * src.Normal[a][2] + wb * src.Normal[b][2] + wc * src.Normal[c][2]); bone[i] = (short)main[a];
                }
        }
    }

    /// The small scorpions' (Stage 1-1), after the cabinet's video (868-941 s): smooth wet shells,
    /// amber legs with pale edges, dark red-orange claws, a cream and orange tail, a nearly black
    /// body with glowing cyan cracks.
    static BossSkin SmallSkin(string folder, int size)
    {
        var s = NewSkin(size); s.Fill = 3; s.Deep = 0.3; s.Mirror = 78; s.MirrorTop = 24; s.Tone = new[] { 1.0, 1.0, 1.0 };
        byte[] colour, normal; float[][] pos; float[] up; short[] bone;
        MediumMap(folder, size, out colour, out normal, out pos, out up, out bone);
        Parallel.For(0, size * size, i =>
        {
            int o = i * 4;
            if (pos[i] == null) { Texel(s, i, Hex("241208"), 0, 0, 0, 0); return; }
            var p = pos[i]; string b = MediumBones[bone[i]];
            double r = colour[o], g = colour[o + 1], bl = colour[o + 2], warm = Smooth(0, 60, r - bl), lum = (0.3 * r + 0.59 * g + 0.11 * bl) / 255;
            double line = warm * Smooth(0.03, 0.34, lum) + (1 - warm) * Smooth(0.02, 0.16, lum); // the map's own ridges
            double patch = Noise3(p[0] * 9, p[1] * 9 + 3, p[2] * 9), crack = 0;
            double[] low, top;
            if (b.Contains("Leg")) { low = HideMix(Hex("4A2810"), Hex("6A3414"), patch); top = Hex("E8B878"); }
            else if (b.StartsWith("Pinscer") || b.Contains("Palm")) { low = HideMix(Hex("4A1206"), Hex("7A2208"), patch); top = Hex("E8743C"); }
            else if (b.StartsWith("Tail")) { low = b == "Tail10" ? Hex("6A2410") : HideMix(Hex("A06434"), Hex("B87C48"), patch); top = b == "Tail10" ? Hex("D8602C") : Hex("FFE8C8"); }
            else if (b.Contains("Arm")) { low = Hex("5A2A10"); top = Hex("E09858"); }
            else
            {
                low = Hex("120C0C"); top = HideMix(Hex("7A3C1C"), Hex("B06030"), warm);
                crack = Bell(Noise3(p[0] * 11, p[1] * 11 + 9, p[2] * 11) - 0.5, 0.012) * Smooth(0.35, 0.5, patch);
            }
            var rgb = HideMix(HideMix(low, top, line), Hex("40D8F0"), crack);
            Texel(s, i, rgb, normal[o + 3] / 127.5 - 1, normal[o + 1] / 127.5 - 1, 0.25 + 0.5 * line, 0);
            if (crack > 0.3) { s.Emissive[o] = 40; s.Emissive[o + 1] = 210; s.Emissive[o + 2] = 240; s.Emissive[o + 3] = Byte(20 * crack); }
        });
        return s;
    }

    /// The medium scorpion's own skin for the boss (its colour, normal, highlight and glow maps,
    /// sharedassets3:47, 46, 39, 26): its blue shell a little greyer, light pebbles at the boss's size.
    static BossSkin FirstSkin(string folder, int size)
    {
        var s = NewSkin(size);
        byte[] colour, normal; float[][] pos; float[] up; short[] bone; int w, h;
        MediumMap(folder, size, out colour, out normal, out pos, out up, out bone);
        var shine = DecodeTexture(folder, "sharedassets3.assets", 39, out w, out h);
        if (w != size || h != size) throw new InvalidDataException("sharedassets3:39: " + w + "x" + h);
        const double cell = 0.0165, depth = 0.12;
        var height = new double[size * size];
        Parallel.For(0, size * size, i => { double id; if (pos[i] != null) height[i] = Pebble(pos[i][0] / cell, pos[i][1] / cell, pos[i][2] / cell, out id); });
        Parallel.For(0, size, y =>
        {
            for (int x = 0; x < size; x++)
            {
                int i = y * size + x, o = i * 4, ix = y * size + (x + 1) % size, iy = ((y + 1) % size) * size + x; double nx = 0, ny = 0;
                double r = colour[o], g = colour[o + 1], b = colour[o + 2], cold = Smooth(10, -10, r - b), grey = 0.3 * r + 0.59 * g + 0.11 * b, k = pos[i] == null ? 1 : 0.7 + 0.45 * height[i];
                var rgb = new[] { k * (r + (grey * 1.08 - r) * 0.5 * cold), k * (g + (grey - g) * 0.5 * cold), k * (b + (grey - b) * 0.5 * cold) };
                if (pos[i] != null && pos[ix] != null) nx = -depth * cell * (height[ix] - height[i]) / Math.Max(cell * 0.03, Dist(pos[ix], pos[i]));
                if (pos[i] != null && pos[iy] != null) ny = -depth * cell * (height[iy] - height[i]) / Math.Max(cell * 0.03, Dist(pos[iy], pos[i]));
                nx += normal[o + 3] / 127.5 - 1; ny += normal[o + 1] / 127.5 - 1;
                double l = Math.Sqrt(nx * nx + ny * ny); if (l > 0.95) { nx *= 0.95 / l; ny *= 0.95 / l; }
                for (int c = 0; c < 3; c++) { s.Diffuse[o + c] = s.Emissive[o + c] = Byte(rgb[c]); s.Specular[o + c] = shine[o + c]; }
                s.Diffuse[o + 3] = s.Specular[o + 3] = 255; s.Emissive[o + 3] = 10;
                s.Normal[o] = s.Normal[o + 2] = 255; s.Normal[o + 1] = Byte(127.5 + 127.5 * ny); s.Normal[o + 3] = Byte(127.5 + 127.5 * nx);
            }
        });
        return s;
    }

    static double Dist(float[] a, float[] b) { return Math.Sqrt((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]) + (a[2] - b[2]) * (a[2] - b[2])); }

    /// A readable texture without its alpha (the shader's cutoff), paler: `opaque:<file>:<path id>:
    /// <RRGGBB>`, half of the way to that colour.
    static byte[] OpaqueTexture(string folder, string spec, string name)
    {
        var f = spec.Split(':'); int w, h;
        var px = DecodeTexture(folder, f[0], long.Parse(f[1]), out w, out h);
        var c = Rgb(f[2]);
        for (int i = 0; i < px.Length; i++) if (i % 4 != 3) px[i] = (byte)((px[i] + c[i % 4]) / 2);
        return DxtTexture(name, w, px, false);
    }

    /// A square texture with mipmaps in DXT1, or DXT5 (`alpha`).
    static byte[] DxtTexture(string name, int size, byte[] px, bool alpha)
    {
        var all = new MemoryStream();
        for (int s = size; ; s /= 2)
        {
            int blocks = Math.Max(1, s / 4), bytes = alpha ? 16 : 8; var level = new byte[blocks * blocks * bytes]; var image = px; int side = s;
            Parallel.For(0, blocks, by => { for (int bx = 0; bx < blocks; bx++) DxtBlock(image, side, bx * 4, by * 4, alpha, level, (by * blocks + bx) * bytes); });
            all.Write(level, 0, level.Length);
            if (s == 1) break;
            px = Half(px, s);
        }
        var data = all.ToArray();
        return new Writer().Str(name).Int(size).Int(size).Int(data.Length).Int(alpha ? 12 : 10)
            .Bool(true).Bool(false).Bool(true).Align()
            .Int(1).Int(2).Int(1).Int(4).Int(0).Int(0).Int(0).Int(1)
            .Int(data.Length).Raw(data).Align().Bytes();
    }

    static void DxtBlock(byte[] px, int size, int x0, int y0, bool alpha, byte[] o, int at)
    {
        var c = new int[16][]; int[] lo = { 255, 255, 255, 255 }, hi = { 0, 0, 0, 0 };
        for (int i = 0; i < 16; i++)
        {
            int p = (Math.Min(size - 1, y0 + i / 4) * size + Math.Min(size - 1, x0 + i % 4)) * 4;
            c[i] = new int[] { px[p], px[p + 1], px[p + 2], px[p + 3] };
            for (int k = 0; k < 4; k++) { lo[k] = Math.Min(lo[k], c[i][k]); hi[k] = Math.Max(hi[k], c[i][k]); }
        }
        if (alpha)
        {
            o[at] = (byte)hi[3]; o[at + 1] = (byte)lo[3]; ulong bits = 0;
            if (hi[3] > lo[3])
                for (int i = 0; i < 16; i++)
                {
                    int q = (int)Math.Round(7.0 * (hi[3] - c[i][3]) / (hi[3] - lo[3])); // 0 the first, 7 the second
                    bits |= (ulong)(q == 0 ? 0 : q == 7 ? 1 : q + 1) << (3 * i);
                }
            for (int k = 0; k < 6; k++) o[at + 2 + k] = (byte)(bits >> (8 * k));
            at += 8;
        }
        Func<int[], int> pack = v => ((v[0] * 31 + 127) / 255 << 11) | ((v[1] * 63 + 127) / 255 << 5) | ((v[2] * 31 + 127) / 255);
        for (int k = 0; k < 3; k++) { int inset = (hi[k] - lo[k]) / 16; hi[k] -= inset; lo[k] += inset; }
        int a = pack(hi), b = pack(lo); uint idx = 0;
        if (a > b)
        {
            double dx = hi[0] - lo[0], dy = hi[1] - lo[1], dz = hi[2] - lo[2], len = dx * dx + dy * dy + dz * dz;
            for (int i = 0; i < 16; i++)
            {
                int q = (int)Math.Round(3 * Math.Max(0, Math.Min(1, ((c[i][0] - lo[0]) * dx + (c[i][1] - lo[1]) * dy + (c[i][2] - lo[2]) * dz) / len)));
                idx |= (uint)(q == 3 ? 0 : q == 0 ? 1 : q == 2 ? 2 : 3) << (2 * i);
            }
        }
        o[at] = (byte)a; o[at + 1] = (byte)(a >> 8); o[at + 2] = (byte)b; o[at + 3] = (byte)(b >> 8);
        for (int k = 0; k < 4; k++) o[at + 4 + k] = (byte)(idx >> (8 * k));
    }
}
