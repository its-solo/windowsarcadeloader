// Monster Eye 5D: the scorpion boss's lost model (Stage 1-1 Cuts 21-34, sharedassets16 57 and the
// parts that fall off, 60 and 61), made from the street's medium scorpion (sharedassets3:54, the
// same creature, readable) on the boss's own skeleton (docs/IMPLEMENTATION.md, Monster Eye 5D).
//
// `boss:<scene>:<renderer's object>` mesh rows (lost-objects.tsv). Both rigs name their bones the
// same way and their axes lie alike: a vertex goes from its bones there to the same bones here,
// `Size` times larger, along the bone as much as the bone itself is longer. Sub-meshes, the
// renderer's materials: head, pincers, legs, crystals, body (on the medium scorpion's UVs, its
// triangles in four and rounded); generated: the head (MonsterEyeBossSkin.cs), the crystals
// (bunches of blades on the back, the legs, the claws, the tail) and the spines.
// A fourth field, `head`: the medium scorpion's own head instead of the generated one.
// `Tail`/`LArm1`: only the triangles of the renderer's own bones (legs, crystals, body; pincer).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// The medium scorpion's bones, in its mesh's order, by the boss's names (without the prefix).
    static readonly string[] MediumBones = ("Hub001 Tail1 Tail2 Tail3 Tail4 Tail5 Tail6 Tail7 Tail8 Tail9 Tail10 RRearLeg1 LRearLeg1 Head Spine Fang_Left Fang_Right "
        + "Pinscer_Right_02 Pinscer_Right_01 Pinscer_Left_01 Pinscer_Left_02 LRearLeg3 LRearLeg2 LRearLegAnkle LFrontLeg3 LFrontLegAnkle LRearMidLegAnkle LFrontMidLeg3 "
        + "LFrontMidLegAnkle LFrontMidLeg2 LRearMidLeg2 LFrontLeg2 LFrontMidLeg1 LRearMidLeg3 LRearMidLeg1 LFrontLeg1 LArm2 LArmPalm LArm1 LArmCollarbone RRearLeg3 "
        + "RRearLeg2 RRearLegAnkle RFrontLeg3 RFrontLegAnkle RRearMidLegAnkle RFrontMidLeg3 RFrontMidLegAnkle RFrontMidLeg2 RRearMidLeg2 RFrontLeg2 RFrontMidLeg1 "
        + "RRearMidLeg3 RRearMidLeg1 RFrontLeg1 RArm2 RArmPalm RArm1 RArmCollarbone LPalmBone001 LPalmBone002 RPalmBone001 RPalmBone002 YuckyThing_Right3 "
        + "YuckyThing_Right2 YuckyThing_Right4 YuckyThing_Left3 YuckyThing_Left2 YuckyThing_Left4").Split(' ');

    /// The bone each one points at (its length is the distance between the two).
    static string NextBone(string n)
    {
        if (n.StartsWith("Tail")) return n == "Tail10" ? null : "Tail" + (int.Parse(n.Substring(4)) + 1);
        if (n == "Hub001") return "Tail1";
        if (n == "Spine") return "Head";
        if (n.EndsWith("ArmCollarbone")) return n.Substring(0, 4) + "1";
        if (n.EndsWith("Arm1")) return n.Substring(0, 4) + "2";
        if (n.EndsWith("Arm2")) return n.Substring(0, 4) + "Palm";
        if (n.EndsWith("_01")) return n.Substring(0, n.Length - 1) + "2";
        if (n.EndsWith("Leg3")) return n.Substring(0, n.Length - 1) + "Ankle";
        if (n.EndsWith("Leg1") || n.EndsWith("Leg2")) return n.Substring(0, n.Length - 1) + (n[n.Length - 1] == '1' ? "2" : "3");
        return null;
    }

    /// Each of the medium scorpion's vertices' heaviest bone.
    static int[] MediumMainBones(byte[] d, int count)
    {
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        p += 4 + BitConverter.ToInt32(d, p) * 44 + 16;
        p += 4 + BitConverter.ToInt32(d, p) * 64;
        p += 4 + BitConverter.ToInt32(d, p) * 4 + 4 + 8;
        p += 4 + (BitConverter.ToInt32(d, p) + 3) / 4 * 4;
        if (BitConverter.ToInt32(d, p) != count) throw new InvalidDataException("sharedassets3:54: skins");
        p += 4;
        return Enumerable.Range(0, count).Select(v => BitConverter.ToInt32(d, p + v * 32 + 16 + 4 * Enumerable.Range(0, 4).OrderByDescending(k => BitConverter.ToSingle(d, p + v * 32 + 4 * k)).First())).ToArray();
    }

    static byte[] BossMesh(string folder, string scene, string objectName, long meshId, string name, string head = "")
    {
        const double Size = 7.2;
        const string prefix = "ScorpionBoss";
        var rig = Rig.Read(folder, scene, objectName, meshId);
        var worlds = rig.Bones.Select(rig.World).ToList();
        var bones = rig.Names.Select(n => n.StartsWith(prefix) ? n.Substring(prefix.Length) : n).ToList();
        bool whole = bones.Count == 71, hand = bones.Contains("LArmPalm") && !whole;

        var d = SerializedFile.Read(Path.Combine(folder, "sharedassets3.assets")).Objects.Single(o => o.PathId == 54 && o.ClassId == MeshClass).Data;
        var src = ReadPlainMesh(d, "sharedassets3:54");
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        p += 4 + BitConverter.ToInt32(d, p) * 44 + 16;
        int poses = BitConverter.ToInt32(d, p); p += 4;
        if (poses != MediumBones.Length) throw new InvalidDataException("sharedassets3:54: " + poses + " bones");
        var bind = new List<double[]>();
        for (int b = 0; b < poses; b++, p += 64) { int at = p; bind.Add(Enumerable.Range(0, 16).Select(i => (double)BitConverter.ToSingle(d, at + 4 * i)).ToArray()); }
        p += 4 + BitConverter.ToInt32(d, p) * 4 + 4 + 8;
        p += 4 + (BitConverter.ToInt32(d, p) + 3) / 4 * 4;
        int skins = BitConverter.ToInt32(d, p); p += 4;
        if (skins != src.Pos.Count) throw new InvalidDataException("sharedassets3:54: " + skins + " skins");

        // each medium bone's matrix: its bind pose, the size, the boss's bone
        var rest = bind.Select(Inverse).ToList();
        Func<double[], double[]> origin = m => new[] { m[3], m[7], m[11] };
        var to = new int[poses]; var move = new double[poses][];
        double ground = whole ? rig.Position(rig.Find(prefix))[1] : 0;
        for (int b = 0; b < poses; b++)
        {
            to[b] = bones.IndexOf(MediumBones[b]);
            if (to[b] < 0) { if (whole) throw new InvalidDataException(objectName + ": no bone " + MediumBones[b]); continue; }
            string next = NextBone(MediumBones[b]);
            int nm = next == null ? -1 : Array.IndexOf(MediumBones, next), nb = next == null ? -1 : bones.IndexOf(next);
            double along = Size;
            if (nm >= 0 && nb >= 0) along = Len(Sub(origin(worlds[nb]), origin(worlds[to[b]]))) / Len(Sub(origin(rest[nm]), origin(rest[b])));
            else if (whole && MediumBones[b].EndsWith("Ankle")) along = (origin(worlds[to[b]])[1] - ground) / rest[b][11];
            move[b] = Mul(worlds[to[b]], Mul(new double[] { along, 0, 0, 0, 0, Size, 0, 0, 0, 0, Size, 0, 0, 0, 0, 1 }, bind[b]));
        }

        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>();
        var skinIndex = new List<int[]>(); var skinWeight = new List<float[]>();
        var place = new int[skins]; var main = new int[skins];
        for (int v = 0; v < skins; v++)
        {
            var w = Enumerable.Range(0, 4).Select(k => BitConverter.ToSingle(d, p + v * 32 + 4 * k)).ToArray();
            var idx = Enumerable.Range(0, 4).Select(k => BitConverter.ToInt32(d, p + v * 32 + 16 + 4 * k)).ToArray();
            main[v] = idx[Array.IndexOf(w, w.Max())];
            place[v] = -1;
            var keep = Enumerable.Range(0, 4).Where(k => w[k] > 0 && move[idx[k]] != null).ToArray();
            if (keep.Length == 0 || move[main[v]] == null) continue;
            double sum = keep.Sum(k => w[k]);
            var at = D3(src.Pos[v]); var n0 = D3(src.Normal[v]);
            var pos = new double[3]; var n = new double[3];
            foreach (int k in keep)
            {
                pos = Add(pos, Scale(Point(move[idx[k]], at), w[k] / sum));
                n = Add(n, Scale(Dir(move[idx[k]], n0), w[k] / sum));
            }
            place[v] = verts.Count;
            verts.Add(pos); normals.Add(Scale(n, 1 / Math.Max(1e-9, Len(n)))); uvs.Add(src.Uv[v]);
            skinIndex.Add(Enumerable.Range(0, 4).Select(k => k < keep.Length ? to[idx[keep[k]]] : 0).ToArray());
            skinWeight.Add(Enumerable.Range(0, 4).Select(k => k < keep.Length ? (float)(w[keep[k]] / sum) : 0f).ToArray());
        }
        // the renderer's sub-meshes: head 0, pincers 1, legs 2, crystals 3, body 4 (tail: 2, 3, 4; claw: 1)
        var parts = Enumerable.Range(0, 5).Select(i => new List<int>()).ToArray();
        for (int i = 0; i < src.Tris.Count; i += 3)
        {
            int a = src.Tris[i], b = src.Tris[i + 1], c = src.Tris[i + 2];
            if (place[a] < 0 || place[b] < 0 || place[c] < 0) continue;
            string n = MediumBones[main[a]];
            int part = n.StartsWith("Head") || n.StartsWith("Fang") || n.StartsWith("Pinscer") || n.StartsWith("Yucky") ? 0
                : n.Contains("Arm") || n.Contains("Palm") ? 1 : n.Contains("Leg") ? 2 : 4;
            parts[part].AddRange(new[] { place[a], place[b], place[c] });
        }
        // the generated head instead of the medium scorpion's (where its front and top are)
        var fromHead = parts[0].Distinct().Select(i => verts[i]).ToList();
        bool ownHead = head == "head";
        if (!ownHead) parts[0].Clear();
        for (int o = 0; o < 5; o++) parts[o] = Rounded(parts[o], verts, normals, uvs, skinIndex, skinWeight);
        // the claws swollen as the video's
        foreach (string side in new[] { "L", "R" })
        {
            int palm = bones.IndexOf(side + "ArmPalm");
            var own = Enumerable.Range(0, verts.Count).Where(v => palm >= 0 && skinIndex[v][Array.IndexOf(skinWeight[v], skinWeight[v].Max())] == palm).ToList();
            if (own.Count == 0) continue;
            var c = Scale(own.Aggregate(new double[3], (q, v) => Add(q, verts[v])), 1.0 / own.Count);
            foreach (int v in own)
            {
                double weight = Enumerable.Range(0, 4).Where(k => skinIndex[v][k] == palm).Sum(k => skinWeight[v][k]);
                verts[v] = Add(verts[v], Scale(Sub(verts[v], c), 0.20 * Smooth(0.5, 1, weight)));
            }
        }
        // spines: along both edges of the tail, the hips and the arms
        int hideVerts = verts.Count;
        Action<int, double[], double[], double, double, double[], int> spine = (bone, foot, dir, length, radius, flat, part) =>
        {
            // a cone, flattened along `flat`, hooked a little
            int near = -1; double best = 1e9;
            for (int v = 0; v < hideVerts; v++) { double q = Len(Sub(verts[v], foot)); if (q < best) { best = q; near = v; } }
            var flatN = Scale(flat, 1 / Len(flat)); var across = Cross(dir, flatN); across = Scale(across, 1 / Len(across)); flatN = Cross(across, dir);
            int first = verts.Count; const int rings = 4, around = 8;
            for (int j = 0; j <= rings; j++)
                for (int i = 0; i <= around; i++)
                {
                    double t = (double)j / rings, a = i * 2 * Math.PI / around, r = radius * Math.Pow(1 - t, 0.8) + 0.002;
                    var outward = Add(Scale(across, Math.Cos(a)), Scale(flatN, 0.45 * Math.Sin(a)));
                    verts.Add(Add(foot, Add(Scale(dir, t * length), Add(Scale(across, -0.25 * length * t * t), Scale(outward, r)))));
                    var n = Add(Add(Scale(across, Math.Cos(a)), Scale(flatN, 2 * Math.Sin(a))), Scale(dir, radius / length)); normals.Add(Scale(n, 1 / Len(n)));
                    uvs.Add(new[] { uvs[near][0] + 0.02f * i / around, uvs[near][1] + 0.02f * (float)t });
                    skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                }
            for (int j = 0; j < rings; j++)
                for (int i = 0; i < around; i++)
                {
                    int a = first + j * (around + 1) + i, b = a + around + 1;
                    foreach (var tri in new[] { new[] { a, a + 1, b }, new[] { a + 1, b + 1, b } })
                    {
                        var fn = Cross(Sub(verts[tri[1]], verts[tri[0]]), Sub(verts[tri[2]], verts[tri[0]]));
                        parts[part].AddRange(Dot(fn, normals[tri[0]]) >= 0 ? tri : new[] { tri[0], tri[2], tri[1] });
                    }
                }
        };
        Func<int, List<int>> mainOf = bone => Enumerable.Range(0, hideVerts).Where(v => skinIndex[v][Array.IndexOf(skinWeight[v], skinWeight[v].Max())] == bone).ToList();
        for (int seg = 0; seg <= 9; seg++)
        {
            int bone = bones.IndexOf(seg == 0 ? "Hub001" : "Tail" + seg), after = bones.IndexOf("Tail" + (seg + 1));
            if (bone < 0 || after < 0) continue;
            var own = mainOf(bone); if (own.Count == 0) continue;
            var from = origin(worlds[bone]); var along = Sub(origin(worlds[after]), from); double seglen = Len(along); along = Scale(along, 1 / seglen);
            foreach (int side in new[] { -1, 1 })
                for (int k = 0; k < 2; k++)
                {
                    double t = (k + 0.5) / 2 * seglen;
                    var ring = own.Where(v => Math.Abs(Dot(Sub(verts[v], from), along) - t) < 0.4 * seglen).ToList(); if (ring.Count == 0) ring = own;
                    int edge = ring.OrderByDescending(v => side * verts[v][0]).First();
                    double wide = Math.Abs(verts[edge][0] - from[0]), len = Math.Min(1.3, 0.75 * wide + 0.2);
                    var dir = Add(new double[] { side, 0, 0 }, Scale(along, 0.55)); dir = Scale(dir, 1 / Len(dir));
                    spine(bone, Sub(verts[edge], Scale(dir, 0.3 * len)), dir, 1.3 * len, Math.Min(0.27 * seglen, 0.55 * len), Cross(dir, along), 4);
                }
        }
        var thorns = new Random(5);
        foreach (string b in bones.Where(x => x.EndsWith("Leg2") || x.EndsWith("Leg3") || x.EndsWith("Arm2")).ToList())
        {
            int bone = bones.IndexOf(b); var own = mainOf(bone).Where(v => normals[v][1] > 0.1).ToList();
            for (int k = 0; k < 4 && own.Count > 0; k++)
            {
                int v = own[thorns.Next(own.Count)]; double len = 0.22 + 0.2 * thorns.NextDouble();
                spine(bone, Sub(verts[v], Scale(normals[v], 0.05)), normals[v], len, 0.4 * len, Cross(normals[v], Math.Abs(normals[v][0]) < 0.9 ? new double[] { 1, 0, 0 } : new double[] { 0, 0, 1 }), b.EndsWith("Arm2") ? 1 : 2);
            }
        }
        if (whole && !ownHead)
        {
            double left = origin(worlds[bones.IndexOf("Fang_Left")])[0] - origin(worlds[bones.IndexOf("Fang_Right")])[0];
            var centre = new[] { origin(worlds[bones.IndexOf("Head")])[0], fromHead.Max(v => v[1]) - 0.93 * BossHeadScale, fromHead.OrderByDescending(v => v[1]).Take(40).Max(v => v[2]) };
            centre[2] = fromHead.Max(v => v[2]) - 1.15 * BossHeadScale;
            AddHead(centre, n => bones.IndexOf(n == "head" ? "Head" : n == "left" == left < 0 ? "Fang_Left" : "Fang_Right"), verts, normals, uvs, skinIndex, skinWeight, parts[0]);
        }
        // crystals: bunches of thin blades on the surface over a bone's place, out of it
        var rng = new Random(3);
        var clusters = whole ? new[] { "Spine:0:-0.9:5:1.5", "Hub001:1.0:-1.6:3:0.8", "Hub001:-1.0:-1.6:3:0.8", "Tail2:0:0:4:1.0", "Tail5:0:0:3:0.8", "LArm1:-1.4:0.6:4:1.0", "RArm1:1.4:0.6:4:1.0",
                "LArmPalm:0:0.4:3:0.9", "RArmPalm:0:0.4:3:0.9", "LFrontLeg2:0:0:3:0.9", "RFrontLeg2:0:0:3:0.9", "LRearMidLeg2:0:0:4:1.0", "RRearMidLeg2:0:0:4:1.0", "LRearLeg2:0:0:4:1.1", "RRearLeg2:0:0:4:1.1" }
            : hand ? new[] { "LArmPalm:0:0.4:3:0.9" } : new[] { "Tail7:0:0:3:0.8" };
        foreach (string spec in clusters)
        {
            var c = spec.Split(':'); int bone = bones.IndexOf(c[0]);
            if (bone < 0) continue;
            double size = F(c[4]); int count = int.Parse(c[3]);
            var centre = Add(origin(worlds[bone]), new double[] { F(c[1]), 0, F(c[2]) });
            for (int k = 0; k < count; k++)
            {
                double ang = k * 2.4 + rng.NextDouble(), off = k == 0 ? 0 : (0.22 + 0.16 * rng.NextDouble()) * size;
                double cx = centre[0] + off * Math.Cos(ang), cz = centre[2] + off * Math.Sin(ang), score = double.MinValue;
                int best = -1;
                for (int v = 0; v < hideVerts; v++)
                {
                    if (skinIndex[v][0] != bone && !(skinIndex[v][1] == bone && skinWeight[v][1] > 0.2)) continue;
                    double q = verts[v][1] - 2.5 * Math.Sqrt((verts[v][0] - cx) * (verts[v][0] - cx) + (verts[v][2] - cz) * (verts[v][2] - cz));
                    if (q > score) { score = q; best = v; }
                }
                if (best < 0) continue;
                double lean = k == 0 ? 0 : 0.35;
                var dir = Add(Add(Scale(normals[best], 0.6), new double[] { 0, 0.8, 0 }), new[] { lean * Math.Cos(ang), 0, lean * Math.Sin(ang) });
                dir = Scale(dir, 1 / Len(dir));
                double len = size * (k == 0 ? 1.0 : 0.4 + 0.4 * rng.NextDouble()), rad = (0.10 + 0.03 * rng.NextDouble()) * size * (k == 0 ? 1.15 : 0.9);
                var spot = Add(verts[best], new[] { 0.6 * (cx - verts[best][0]), 0, 0.6 * (cz - verts[best][2]) });
                var foot = Sub(spot, Scale(dir, 0.25));
                var u = Cross(dir, Math.Abs(dir[1]) < 0.9 ? new double[] { 0, 1, 0 } : new double[] { 1, 0, 0 }); u = Scale(u, 1 / Len(u)); var w2 = Cross(dir, u);
                double spin = rng.NextDouble() * 3; var u0 = u; u = Add(Scale(u0, Math.Cos(spin)), Scale(w2, Math.Sin(spin))); w2 = Cross(dir, u);
                // a flattened hexagonal blade: narrow foot, widest a third up, a long point; flat facets
                var at = new Func<double, double, int, double[]>((t, r, i) => Add(foot, Add(Scale(dir, t * (len + 0.25)), Add(Scale(u, r * Math.Cos(i * Math.PI / 3)), Scale(w2, 0.62 * r * Math.Sin(i * Math.PI / 3))))));
                Action<double[], double[], double[], double[], float[], float[], float[]> face = (q0, q1, q2, outward, t0, t1, t2) =>
                {
                    var fn = Cross(Sub(q1, q0), Sub(q2, q0)); fn = Scale(fn, 1 / Math.Max(1e-9, Len(fn)));
                    if (Dot(fn, outward) < 0) { var x = q1; q1 = q2; q2 = x; var y = t1; t1 = t2; t2 = y; fn = Scale(fn, -1); }
                    var qs = new[] { q0, q1, q2 }; var ts = new[] { t0, t1, t2 };
                    for (int e = 0; e < 3; e++)
                    {
                        parts[3].Add(verts.Count); verts.Add(qs[e]); normals.Add(fn); uvs.Add(ts[e]);
                        skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                    }
                };
                for (int i = 0; i < 6; i++)
                {
                    var outward = Add(Scale(u, Math.Cos((i + 0.5) * Math.PI / 3)), Scale(w2, Math.Sin((i + 0.5) * Math.PI / 3)));
                    float ua = i / 6f, ub = (i + 1) / 6f;
                    var a0 = at(0, rad * 0.7, i); var a1 = at(0, rad * 0.7, i + 1); var b0 = at(0.42, rad, i); var b1 = at(0.42, rad, i + 1); var tip = at(1.0, 0, 0);
                    face(a0, b0, a1, outward, new[] { ua, 0f }, new[] { ua, 0.42f }, new[] { ub, 0f }); face(a1, b0, b1, outward, new[] { ub, 0f }, new[] { ua, 0.42f }, new[] { ub, 0.42f });
                    face(b0, tip, b1, outward, new[] { ua, 0.42f }, new[] { (ua + ub) / 2, 1f }, new[] { ub, 0.42f });
                }
            }
        }
        var order = whole ? new[] { 0, 1, 2, 3, 4 } : hand ? new[] { 1 } : new[] { 2, 3, 4 };
        if (hand) parts[1].AddRange(parts[3]);
        var tris = new List<int>(); var counts = new List<int>();
        foreach (int o in order)
        {
            if (parts[o].Count == 0) parts[o].AddRange(new[] { 0, 0, 0 });
            tris.AddRange(parts[o]); counts.Add(parts[o].Count);
        }
        return SkinnedMeshBytes(folder, name, rig.Bones, worlds, rig.World(rig.Renderer), verts, normals, uvs, skinIndex, skinWeight, tris,
            "the boss, " + objectName + " " + scene, verts.Max(v => v[1]) - verts.Min(v => v[1]), counts.Count, counts, UvTangents(verts, normals, uvs, tris));
    }

    /// The triangles in four, the new points out on the curve their edge's ends' normals tell
    /// (Phong tessellation): the medium scorpion's flat sides rounded at the boss's size. Twins
    /// over a seam of the texture move alike.
    static List<int> Rounded(List<int> tris, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int[]> skinIndex, List<float[]> skinWeight)
    {
        Func<double[], string> key = v => Math.Round(v[0] * 1e4) + "," + Math.Round(v[1] * 1e4) + "," + Math.Round(v[2] * 1e4);
        var smooth = new Dictionary<string, double[]>();
        foreach (int i in tris.Distinct()) { double[] n; var k = key(verts[i]); smooth[k] = smooth.TryGetValue(k, out n) ? Add(n, normals[i]) : normals[i]; }
        var middle = new Dictionary<long, int>(); var o = new List<int>();
        Func<int, int, int> mid = (a, b) =>
        {
            long k = Math.Min(a, b) * 100000L + Math.Max(a, b); int m;
            if (middle.TryGetValue(k, out m)) return m;
            var p = Scale(Add(verts[a], verts[b]), 0.5);
            var na = smooth[key(verts[a])]; na = Scale(na, 1 / Math.Max(1e-9, Len(na))); var nb = smooth[key(verts[b])]; nb = Scale(nb, 1 / Math.Max(1e-9, Len(nb)));
            var pa = Sub(p, Scale(na, Dot(Sub(p, verts[a]), na))); var pb = Sub(p, Scale(nb, Dot(Sub(p, verts[b]), nb)));
            var n = Add(normals[a], normals[b]);
            var weight = new Dictionary<int, double>();
            foreach (int v in new[] { a, b }) for (int j = 0; j < 4; j++) { double w; weight.TryGetValue(skinIndex[v][j], out w); weight[skinIndex[v][j]] = w + skinWeight[v][j]; }
            var top = weight.Where(w => w.Value > 0).OrderByDescending(w => w.Value).ThenBy(w => w.Key).Take(4).ToList(); double sum = top.Sum(w => w.Value);
            middle[k] = m = verts.Count;
            verts.Add(Add(Scale(p, 0.2), Scale(Add(pa, pb), 0.4))); normals.Add(Scale(n, 1 / Math.Max(1e-9, Len(n))));
            uvs.Add(new[] { (uvs[a][0] + uvs[b][0]) / 2, (uvs[a][1] + uvs[b][1]) / 2 });
            skinIndex.Add(Enumerable.Range(0, 4).Select(j => j < top.Count ? top[j].Key : 0).ToArray());
            skinWeight.Add(Enumerable.Range(0, 4).Select(j => j < top.Count ? (float)(top[j].Value / sum) : 0f).ToArray());
            return m;
        };
        for (int t = 0; t < tris.Count; t += 3)
        {
            int a = tris[t], b = tris[t + 1], c = tris[t + 2], ab = mid(a, b), bc = mid(b, c), ca = mid(c, a);
            o.AddRange(new[] { a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca });
        }
        return o;
    }
}
