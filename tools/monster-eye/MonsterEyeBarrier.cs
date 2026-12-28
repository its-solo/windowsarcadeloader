// Monster Eye 5D: the parking garage's barrier (Stage 5 Cut03's b443_b, sharedassets103), which
// the car breaks when it drives in: its four meshes and its clip were lost, its objects' places
// are in level102 (docs/IMPLEMENTATION.md, Monster Eye 5D, "The garage's barrier").
//
// `barrier:<part>` mesh rows (lost-objects.tsv), sized as the whole barrier's twin beside it
// (sharedassets120:85, b443) turned round: the four objects' pivots are where that puts them.
// - `post`: the box the arm hangs on, orange;
// - `arm0`, `arm1`, `arm2`: the arm's three pieces from its far end's to the post's, striped red
//   and white as in the cabinet's video (video2 38:01-38:05).
// UVs: orange u < 0.33, red 0.33-0.66, white above (the `uv:` texture of the row beside them).
using System;
using System.Collections.Generic;

public static partial class MonsterEyeRebuild
{
    /// A `barrier` mesh row (see the file's comment), in its object's frame (z up, -y ahead).
    static byte[] BarrierMesh(string folder, string part, string name)
    {
        var verts = new List<double[]>(); var normals = new List<double[]>();
        var uvs = new List<float[]>(); var tris = new List<int>();
        double[] pivot;
        // a box between two world corners, one color
        Action<double, double, double, double, double, double, double> box = null;
        double[] p = null;
        box = (x0, y0, z0, x1, y1, z1, u) =>
        {
            double[] a = { x0 - p[0], p[2] - z1, y0 - p[1] }, b = { x1 - p[0], p[2] - z0, y1 - p[1] };
            for (int axis = 0; axis < 3; axis++)
                for (int side = 0; side < 2; side++)
                {
                    int s = (axis + 1) % 3, t = (axis + 2) % 3, first = verts.Count;
                    var n = new double[3]; n[axis] = side == 0 ? -1 : 1;
                    for (int c = 0; c < 4; c++)
                    {
                        var v = new double[3];
                        v[axis] = side == 0 ? a[axis] : b[axis];
                        v[s] = c == 1 || c == 2 ? b[s] : a[s];
                        v[t] = c >= 2 ? b[t] : a[t];
                        verts.Add(v); normals.Add(n); uvs.Add(new[] { (float)u, 0.5f });
                    }
                    foreach (int k in side == 1 ? new[] { 0, 1, 2, 0, 2, 3 } : new[] { 0, 2, 1, 0, 3, 2 }) tris.Add(first + k);
                }
        };
        const double Orange = 0.16, Red = 0.5, White = 0.83;
        if (part == "post")
        {
            pivot = new[] { -23.62526, 0.47538, 20.80556 };
            p = pivot;
            box(-25.43, -0.046, 20.60, -25.07, 0.994, 20.89, Orange);
        }
        else
        {
            int i = part[3] - '0';
            pivot = new[] { new[] { -24.52307, 0.80926, 20.98826 }, new[] { -23.51517, 0.79941, 20.98826 }, new[] { -22.40441, 0.80926, 20.98826 } }[i];
            p = pivot;
            double[] cut = { -25.466, -24.02, -22.96, -21.776 };
            // the stripes' ends along x, white first
            double[] ends = { -24.60, -23.50, -22.90, -22.25, -21.776 };
            double x = cut[i];
            for (int k = 0; k < ends.Length && x < cut[i + 1]; k++)
            {
                if (ends[k] <= x) continue;
                double to = Math.Min(ends[k], cut[i + 1]);
                box(x, 0.745, 20.96, to, 0.875, 21.02, k % 2 == 0 ? White : Red);
                x = to;
            }
        }
        return StaticMeshBytes(folder, name, verts, normals, uvs, tris, "the garage's barrier, " + part);
    }
}
