// SPDX-License-Identifier: GPL-3.0-or-later
// Discratcher Koikatsu Bridge — BepInEx 5 plugin (strict C# 5 syntax for Framework64 csc.exe).
// Supports 3D textured GLB export + rigid motion, transparent dual-BG RGBA PNG capture,
// Timeline/Animator/Turntable multi-frame sequences, and real-time Live Workspace Sync.

using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Net;
using System.Reflection;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using BepInEx;
using BepInEx.Configuration;
using BepInEx.Logging;
using UnityEngine;

namespace DiscratcherKoikatsuBridge
{
    public enum ExportScope
    {
        SELECTED = 0,
        ALL_CHARAS = 1,
        VISIBLE_SCENE = 2
    }

    public enum LiveMode
    {
        MODEL = 0,
        PICTURE = 1,
        SEQUENCE = 2
    }

    public enum PictureCameraMode
    {
        VIEWPORT = 0,
        AUTO_FRONT = 1
    }

    public enum RigidMotionMode
    {
        NONE = 0,
        TURNTABLE = 1,
        TIMELINE = 2
    }

    public enum SequenceSourceMode
    {
        TIMELINE = 0,
        ANIMATOR = 1,
        TURNTABLE = 2
    }

    public class GlbPrimitiveData
    {
        public Vector3[] Positions;
        public Vector3[] Normals;
        public Vector2[] UVs;
        public int[] Indices;
        public int MaterialIndex;
    }

    public class GlbMaterialData
    {
        public float[] BaseColorFactor;
        public byte[] PngBytes;
    }

    /// <summary>
    /// Self-contained pure-C# glTF 2.0 binary (.glb) builder.
    /// Produces standard Y-up right-handed GLB 2.0 matching crates/disc-core/src/holo/model3d.rs.
    /// </summary>
    public static class GlbExporter
    {
        private static string FmtFloat(float v)
        {
            if (float.IsNaN(v) || float.IsInfinity(v)) v = 0.0f;
            return v.ToString("R", CultureInfo.InvariantCulture);
        }

        private static string EscapeJson(string s)
        {
            if (s == null) return "";
            StringBuilder sb = new StringBuilder(s.Length + 8);
            for (int i = 0; i < s.Length; i++)
            {
                char c = s[i];
                if (c == '\\') sb.Append("\\\\");
                else if (c == '"') sb.Append("\\\"");
                else if (c == '\n') sb.Append("\\n");
                else if (c == '\r') sb.Append("\\r");
                else if (c == '\t') sb.Append("\\t");
                else sb.Append(c);
            }
            return sb.ToString();
        }

        public static bool BuildGlb(List<GlbPrimitiveData> primitives, List<GlbMaterialData> materials, out byte[] glbBytes)
        {
            glbBytes = null;
            if (primitives == null || primitives.Count == 0)
            {
                return false;
            }
            if (materials == null || materials.Count == 0)
            {
                materials = new List<GlbMaterialData>();
                GlbMaterialData defMat = new GlbMaterialData();
                defMat.BaseColorFactor = new float[] { 1f, 1f, 1f, 1f };
                materials.Add(defMat);
            }

            MemoryStream bin = new MemoryStream();
            BinaryWriter bw = new BinaryWriter(bin);
            List<string> bufferViewsJson = new List<string>();
            List<string> accessorsJson = new List<string>();
            List<string> primitivesJson = new List<string>();
            List<string> imagesJson = new List<string>();
            List<string> texturesJson = new List<string>();
            List<string> materialsJson = new List<string>();

            // 1. Write PNG textures to BIN chunk
            int[] matToTex = new int[materials.Count];
            for (int m = 0; m < materials.Count; m++)
            {
                matToTex[m] = -1;
                GlbMaterialData mat = materials[m];
                if (mat != null && mat.PngBytes != null && mat.PngBytes.Length > 0)
                {
                    while ((bin.Position % 4) != 0) bw.Write((byte)0);
                    int imgOffset = (int)bin.Position;
                    bw.Write(mat.PngBytes);
                    int imgLen = mat.PngBytes.Length;
                    int bvIdx = bufferViewsJson.Count;
                    bufferViewsJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"buffer\":0,\"byteOffset\":{0},\"byteLength\":{1}}}", imgOffset, imgLen));
                    int imgIdx = imagesJson.Count;
                    imagesJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"bufferView\":{0},\"mimeType\":\"image/png\"}}", bvIdx));
                    int texIdx = texturesJson.Count;
                    texturesJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"source\":{0}}}", imgIdx));
                    matToTex[m] = texIdx;
                }
                float[] factor = (mat != null && mat.BaseColorFactor != null && mat.BaseColorFactor.Length >= 4)
                    ? mat.BaseColorFactor
                    : new float[] { 1f, 1f, 1f, 1f };
                StringBuilder msb = new StringBuilder();
                msb.Append("{\"pbrMetallicRoughness\":{\"baseColorFactor\":[");
                msb.Append(FmtFloat(factor[0])).Append(',');
                msb.Append(FmtFloat(factor[1])).Append(',');
                msb.Append(FmtFloat(factor[2])).Append(',');
                msb.Append(FmtFloat(factor[3])).Append("]");
                if (matToTex[m] >= 0)
                {
                    msb.Append(",\"baseColorTexture\":{\"index\":").Append(matToTex[m]).Append("}");
                }
                msb.Append(",\"metallicFactor\":0.0,\"roughnessFactor\":0.8}}");
                materialsJson.Add(msb.ToString());
            }

            // 2. Write primitives (POSITION, NORMAL, TEXCOORD_0, INDICES)
            for (int p = 0; p < primitives.Count; p++)
            {
                GlbPrimitiveData prim = primitives[p];
                if (prim == null || prim.Positions == null || prim.Positions.Length == 0 || prim.Indices == null || prim.Indices.Length < 3)
                {
                    continue;
                }
                int vCount = prim.Positions.Length;
                bool hasNormals = prim.Normals != null && prim.Normals.Length == vCount;
                bool hasUvs = prim.UVs != null && prim.UVs.Length == vCount;

                // POSITION
                while ((bin.Position % 4) != 0) bw.Write((byte)0);
                int posOffset = (int)bin.Position;
                Vector3 minP = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
                Vector3 maxP = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);
                for (int i = 0; i < vCount; i++)
                {
                    Vector3 v = prim.Positions[i];
                    if (v.x < minP.x) minP.x = v.x;
                    if (v.y < minP.y) minP.y = v.y;
                    if (v.z < minP.z) minP.z = v.z;
                    if (v.x > maxP.x) maxP.x = v.x;
                    if (v.y > maxP.y) maxP.y = v.y;
                    if (v.z > maxP.z) maxP.z = v.z;
                    bw.Write(v.x);
                    bw.Write(v.y);
                    bw.Write(v.z);
                }
                int posBv = bufferViewsJson.Count;
                bufferViewsJson.Add(string.Format(CultureInfo.InvariantCulture,
                    "{{\"buffer\":0,\"byteOffset\":{0},\"byteLength\":{1},\"target\":34962}}", posOffset, vCount * 12));
                int posAcc = accessorsJson.Count;
                accessorsJson.Add(string.Format(CultureInfo.InvariantCulture,
                    "{{\"bufferView\":{0},\"componentType\":5126,\"count\":{1},\"type\":\"VEC3\",\"min\":[{2},{3},{4}],\"max\":[{5},{6},{7}]}}",
                    posBv, vCount, FmtFloat(minP.x), FmtFloat(minP.y), FmtFloat(minP.z), FmtFloat(maxP.x), FmtFloat(maxP.y), FmtFloat(maxP.z)));

                int normAcc = -1;
                if (hasNormals)
                {
                    int normOffset = (int)bin.Position;
                    for (int i = 0; i < vCount; i++)
                    {
                        Vector3 n = prim.Normals[i];
                        bw.Write(n.x);
                        bw.Write(n.y);
                        bw.Write(n.z);
                    }
                    int normBv = bufferViewsJson.Count;
                    bufferViewsJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"buffer\":0,\"byteOffset\":{0},\"byteLength\":{1},\"target\":34962}}", normOffset, vCount * 12));
                    normAcc = accessorsJson.Count;
                    accessorsJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"bufferView\":{0},\"componentType\":5126,\"count\":{1},\"type\":\"VEC3\"}}", normBv, vCount));
                }

                int uvAcc = -1;
                if (hasUvs)
                {
                    int uvOffset = (int)bin.Position;
                    for (int i = 0; i < vCount; i++)
                    {
                        Vector2 uv = prim.UVs[i];
                        bw.Write(uv.x);
                        bw.Write(uv.y);
                    }
                    int uvBv = bufferViewsJson.Count;
                    bufferViewsJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"buffer\":0,\"byteOffset\":{0},\"byteLength\":{1},\"target\":34962}}", uvOffset, vCount * 8));
                    uvAcc = accessorsJson.Count;
                    accessorsJson.Add(string.Format(CultureInfo.InvariantCulture,
                        "{{\"bufferView\":{0},\"componentType\":5126,\"count\":{1},\"type\":\"VEC2\"}}", uvBv, vCount));
                }

                // INDICES (UNSIGNED_INT 5125)
                while ((bin.Position % 4) != 0) bw.Write((byte)0);
                int idxOffset = (int)bin.Position;
                for (int i = 0; i < prim.Indices.Length; i++)
                {
                    bw.Write((uint)prim.Indices[i]);
                }
                int idxBv = bufferViewsJson.Count;
                bufferViewsJson.Add(string.Format(CultureInfo.InvariantCulture,
                    "{{\"buffer\":0,\"byteOffset\":{0},\"byteLength\":{1},\"target\":34963}}", idxOffset, prim.Indices.Length * 4));
                int idxAcc = accessorsJson.Count;
                accessorsJson.Add(string.Format(CultureInfo.InvariantCulture,
                    "{{\"bufferView\":{0},\"componentType\":5125,\"count\":{1},\"type\":\"SCALAR\"}}", idxBv, prim.Indices.Length));

                int matIdx = prim.MaterialIndex;
                if (matIdx < 0 || matIdx >= materialsJson.Count) matIdx = 0;

                StringBuilder psb = new StringBuilder();
                psb.Append("{\"attributes\":{\"POSITION\":").Append(posAcc);
                if (normAcc >= 0) psb.Append(",\"NORMAL\":").Append(normAcc);
                if (uvAcc >= 0) psb.Append(",\"TEXCOORD_0\":").Append(uvAcc);
                psb.Append("},\"indices\":").Append(idxAcc);
                psb.Append(",\"material\":").Append(matIdx).Append("}");
                primitivesJson.Add(psb.ToString());
            }

            if (primitivesJson.Count == 0)
            {
                bw.Close();
                return false;
            }

            while ((bin.Position % 4) != 0) bw.Write((byte)0);
            bw.Flush();
            byte[] binData = bin.ToArray();
            bw.Close();

            StringBuilder json = new StringBuilder();
            json.Append("{\"asset\":{\"version\":\"2.0\",\"generator\":\"DiscratcherKoikatsuBridge\"},");
            json.Append("\"scene\":0,\"scenes\":[{\"nodes\":[0]}],\"nodes\":[{\"mesh\":0}],");
            json.Append("\"meshes\":[{\"primitives\":[").Append(string.Join(",", primitivesJson.ToArray())).Append("]}],");
            json.Append("\"materials\":[").Append(string.Join(",", materialsJson.ToArray())).Append("],");
            if (texturesJson.Count > 0)
            {
                json.Append("\"textures\":[").Append(string.Join(",", texturesJson.ToArray())).Append("],");
                json.Append("\"images\":[").Append(string.Join(",", imagesJson.ToArray())).Append("],");
            }
            json.Append("\"buffers\":[{\"byteLength\":").Append(binData.Length).Append("}],");
            json.Append("\"bufferViews\":[").Append(string.Join(",", bufferViewsJson.ToArray())).Append("],");
            json.Append("\"accessors\":[").Append(string.Join(",", accessorsJson.ToArray())).Append("]}");

            byte[] jsonRaw = Encoding.UTF8.GetBytes(json.ToString());
            int jsonPad = (4 - (jsonRaw.Length % 4)) % 4;
            int jsonChunkLen = jsonRaw.Length + jsonPad;
            int totalLen = 12 + 8 + jsonChunkLen + 8 + binData.Length;

            using (MemoryStream glbStream = new MemoryStream(totalLen))
            using (BinaryWriter gw = new BinaryWriter(glbStream))
            {
                gw.Write((uint)0x46546C67); // "glTF"
                gw.Write((uint)2);          // version 2
                gw.Write((uint)totalLen);

                gw.Write((uint)jsonChunkLen);
                gw.Write((uint)0x4E4F534A); // "JSON"
                gw.Write(jsonRaw);
                for (int i = 0; i < jsonPad; i++) gw.Write((byte)0x20);

                gw.Write((uint)binData.Length);
                gw.Write((uint)0x004E4942); // "BIN"
                gw.Write(binData);

                gw.Flush();
                glbBytes = glbStream.ToArray();
            }
            return true;
        }
    }

    internal static class GameReflection
    {
        private static bool _probed;
        private static Type _chaControlType;
        private static Type _studioType;
        private static Type _ociCharType;
        private static Type _ociItemType;
        private static Type _timelineType;
        private static Type _imageConversionType;
        private static MethodInfo _encodeToPngStatic;
        private static MethodInfo _encodeToPngInstance;

        private static void EnsureProbed()
        {
            if (_probed) return;
            _probed = true;
            Assembly[] asms = AppDomain.CurrentDomain.GetAssemblies();
            for (int i = 0; i < asms.Length; i++)
            {
                Assembly a = asms[i];
                if (_chaControlType == null) _chaControlType = a.GetType("ChaControl", false);
                if (_studioType == null) _studioType = a.GetType("Studio.Studio", false);
                if (_ociCharType == null) _ociCharType = a.GetType("Studio.OCIChar", false);
                if (_ociItemType == null) _ociItemType = a.GetType("Studio.OCIItem", false);
                if (_timelineType == null) _timelineType = a.GetType("Timeline.Timeline", false);
                if (_imageConversionType == null) _imageConversionType = a.GetType("UnityEngine.ImageConversion", false);
            }
            if (_imageConversionType != null)
            {
                _encodeToPngStatic = _imageConversionType.GetMethod("EncodeToPNG", BindingFlags.Public | BindingFlags.Static, null, new Type[] { typeof(Texture2D) }, null);
            }
            _encodeToPngInstance = typeof(Texture2D).GetMethod("EncodeToPNG", BindingFlags.Public | BindingFlags.Instance, null, Type.EmptyTypes, null);
        }

        public static byte[] EncodeToPng(Texture2D tex)
        {
            if (tex == null) return null;
            EnsureProbed();
            if (_encodeToPngStatic != null)
            {
                return (byte[])_encodeToPngStatic.Invoke(null, new object[] { tex });
            }
            if (_encodeToPngInstance != null)
            {
                return (byte[])_encodeToPngInstance.Invoke(tex, null);
            }
            return null;
        }

        public static object GetStudioInstance()
        {
            EnsureProbed();
            if (_studioType == null) return null;
            PropertyInfo prop = _studioType.GetProperty("Instance", BindingFlags.Public | BindingFlags.Static);
            if (prop == null && _studioType.BaseType != null)
            {
                prop = _studioType.BaseType.GetProperty("Instance", BindingFlags.Public | BindingFlags.Static);
            }
            return prop != null ? prop.GetValue(null, null) : null;
        }

        public static string GetCharaFullName(object chaCtrl)
        {
            if (chaCtrl == null) return null;
            try
            {
                PropertyInfo fp = chaCtrl.GetType().GetProperty("fileParam", BindingFlags.Public | BindingFlags.Instance);
                object param = fp != null ? fp.GetValue(chaCtrl, null) : null;
                if (param != null)
                {
                    PropertyInfo fn = param.GetType().GetProperty("fullname", BindingFlags.Public | BindingFlags.Instance);
                    if (fn != null)
                    {
                        string s = fn.GetValue(param, null) as string;
                        if (!string.IsNullOrEmpty(s)) return s.Trim();
                    }
                }
            }
            catch { }
            return null;
        }

        public static GameObject GetCharaRoot(object chaCtrl)
        {
            if (chaCtrl == null) return null;
            try
            {
                PropertyInfo topProp = chaCtrl.GetType().GetProperty("objTop", BindingFlags.Public | BindingFlags.Instance);
                GameObject top = topProp != null ? topProp.GetValue(chaCtrl, null) as GameObject : null;
                if (top != null) return top;
                Component comp = chaCtrl as Component;
                return comp != null ? comp.gameObject : null;
            }
            catch
            {
                return null;
            }
        }

        public static Animator GetCharaAnimator(object chaCtrl)
        {
            if (chaCtrl == null) return null;
            try
            {
                PropertyInfo p = chaCtrl.GetType().GetProperty("animBody", BindingFlags.Public | BindingFlags.Instance);
                return p != null ? p.GetValue(chaCtrl, null) as Animator : null;
            }
            catch
            {
                return null;
            }
        }

        public static void CollectTargets(ExportScope scope, out List<GameObject> roots, out string derivedName, out Animator primaryAnimator)
        {
            EnsureProbed();
            roots = new List<GameObject>();
            derivedName = null;
            primaryAnimator = null;
            HashSet<int> seenIds = new HashSet<int>();

            object studio = GetStudioInstance();
            if (studio != null && scope == ExportScope.SELECTED)
            {
                MethodInfo getSel = studio.GetType().GetMethod("GetSelectObjectCtrl", BindingFlags.Public | BindingFlags.Instance);
                IEnumerable selected = getSel != null ? getSel.Invoke(studio, null) as IEnumerable : null;
                if (selected != null)
                {
                    foreach (object oci in selected)
                    {
                        if (oci == null) continue;
                        AddOciTarget(oci, roots, seenIds, ref derivedName, ref primaryAnimator);
                    }
                }
            }
            else if (studio != null && scope == ExportScope.VISIBLE_SCENE)
            {
                FieldInfo dicField = studio.GetType().GetField("dicObjectCtrl", BindingFlags.Public | BindingFlags.Instance);
                IDictionary dic = dicField != null ? dicField.GetValue(studio) as IDictionary : null;
                if (dic != null)
                {
                    foreach (object oci in dic.Values)
                    {
                        if (oci == null) continue;
                        AddOciTarget(oci, roots, seenIds, ref derivedName, ref primaryAnimator);
                    }
                }
            }

            if (roots.Count == 0 && _chaControlType != null)
            {
                UnityEngine.Object[] found = UnityEngine.Object.FindObjectsOfType(_chaControlType);
                for (int i = 0; i < found.Length; i++)
                {
                    object cha = found[i];
                    GameObject root = GetCharaRoot(cha);
                    if (root == null || !root.activeInHierarchy) continue;
                    if (seenIds.Add(root.GetInstanceID()))
                    {
                        roots.Add(root);
                        if (string.IsNullOrEmpty(derivedName)) derivedName = GetCharaFullName(cha) ?? root.name;
                        if (primaryAnimator == null) primaryAnimator = GetCharaAnimator(cha);
                    }
                    if (scope == ExportScope.SELECTED) break;
                }
            }

            if (string.IsNullOrEmpty(derivedName))
            {
                derivedName = roots.Count > 0 ? roots[0].name : "koikatsu_export";
            }
        }

        private static void AddOciTarget(object oci, List<GameObject> roots, HashSet<int> seenIds, ref string derivedName, ref Animator primaryAnimator)
        {
            if (_ociCharType != null && _ociCharType.IsInstanceOfType(oci))
            {
                FieldInfo ciField = oci.GetType().GetField("charInfo", BindingFlags.Public | BindingFlags.Instance);
                object cha = ciField != null ? ciField.GetValue(oci) : null;
                GameObject root = GetCharaRoot(cha);
                if (root != null && root.activeInHierarchy && seenIds.Add(root.GetInstanceID()))
                {
                    roots.Add(root);
                    if (string.IsNullOrEmpty(derivedName)) derivedName = GetCharaFullName(cha) ?? root.name;
                    if (primaryAnimator == null) primaryAnimator = GetCharaAnimator(cha);
                }
                return;
            }
            if (_ociItemType != null && _ociItemType.IsInstanceOfType(oci))
            {
                FieldInfo itemField = oci.GetType().GetField("objectItem", BindingFlags.Public | BindingFlags.Instance);
                GameObject itemGo = itemField != null ? itemField.GetValue(oci) as GameObject : null;
                if (itemGo != null && itemGo.activeInHierarchy && seenIds.Add(itemGo.GetInstanceID()))
                {
                    roots.Add(itemGo);
                    if (string.IsNullOrEmpty(derivedName)) derivedName = itemGo.name;
                    if (primaryAnimator == null) primaryAnimator = itemGo.GetComponentInChildren<Animator>();
                }
                return;
            }
            FieldInfo goField = oci.GetType().GetField("guideObject", BindingFlags.Public | BindingFlags.Instance);
            object guide = goField != null ? goField.GetValue(oci) : null;
            if (guide != null)
            {
                PropertyInfo tt = guide.GetType().GetProperty("transformTarget", BindingFlags.Public | BindingFlags.Instance);
                Transform tr = tt != null ? tt.GetValue(guide, null) as Transform : null;
                if (tr != null && tr.gameObject.activeInHierarchy && seenIds.Add(tr.gameObject.GetInstanceID()))
                {
                    roots.Add(tr.gameObject);
                    if (string.IsNullOrEmpty(derivedName)) derivedName = tr.gameObject.name;
                }
            }
        }

        public static bool IsTimelineAvailable(out float duration, out float playbackTime, out bool isPlaying)
        {
            EnsureProbed();
            duration = 0f;
            playbackTime = 0f;
            isPlaying = false;
            if (_timelineType == null) return false;
            try
            {
                FieldInfo selfField = _timelineType.GetField("_self", BindingFlags.NonPublic | BindingFlags.Static);
                if (selfField == null || selfField.GetValue(null) == null) return false;
                PropertyInfo durProp = _timelineType.GetProperty("duration", BindingFlags.Public | BindingFlags.Static);
                PropertyInfo ptProp = _timelineType.GetProperty("playbackTime", BindingFlags.Public | BindingFlags.Static);
                PropertyInfo ipProp = _timelineType.GetProperty("isPlaying", BindingFlags.Public | BindingFlags.Static);
                if (durProp == null) return false;
                duration = Convert.ToSingle(durProp.GetValue(null, null), CultureInfo.InvariantCulture);
                playbackTime = ptProp != null ? Convert.ToSingle(ptProp.GetValue(null, null), CultureInfo.InvariantCulture) : 0f;
                isPlaying = ipProp != null && Convert.ToBoolean(ipProp.GetValue(null, null), CultureInfo.InvariantCulture);
                return duration > 0.001f;
            }
            catch
            {
                return false;
            }
        }

        public static void SetTimelinePlaying(bool playing)
        {
            EnsureProbed();
            if (_timelineType == null) return;
            try
            {
                PropertyInfo ipProp = _timelineType.GetProperty("isPlaying", BindingFlags.Public | BindingFlags.Static);
                if (ipProp != null) ipProp.SetValue(null, playing, null);
            }
            catch { }
        }

        public static void SeekTimeline(float t)
        {
            EnsureProbed();
            if (_timelineType == null) return;
            try
            {
                FieldInfo selfField = _timelineType.GetField("_self", BindingFlags.NonPublic | BindingFlags.Static);
                object self = selfField != null ? selfField.GetValue(null) : null;
                if (self == null) return;
                MethodInfo seek = _timelineType.GetMethod("SeekPlaybackTime", BindingFlags.NonPublic | BindingFlags.Instance);
                if (seek != null) seek.Invoke(self, new object[] { t });
            }
            catch { }
        }
    }

    [BepInPlugin("dev.popcornboom.discratcher.koikatsu", "Discratcher Koikatsu Bridge", "1.0.0")]
    public class DiscratcherKoikatsuBridge : BaseUnityPlugin
    {
        public const string DefaultBridgeUrl = "http://127.0.0.1:47821";
        private static readonly string[] IgnoredNameTokens = new string[] { "guide", "gizmo", "collider", "p_cf_body_bone", "studio/col", "hitobj" };

        private ConfigEntry<KeyCode> _cfgToggleKey;
        private ConfigEntry<string> _cfgBridgeUrl;
        private ConfigEntry<float> _cfgWinX;
        private ConfigEntry<float> _cfgWinY;

        private bool _uiOpen = false;
        private Rect _winRect = new Rect(24f, 24f, 340f, 640f);
        private Vector2 _scroll = Vector2.zero;

        // UI & sync settings
        private bool _liveSyncEnabled = false;
        private LiveMode _liveMode = LiveMode.MODEL;
        private float _liveDebounceSec = 0.8f;
        private string _liveStatus = "";

        private bool _updateLinkedItem = true;
        private string _statusText = "";
        private ExportScope _scope = ExportScope.SELECTED;
        private bool _alignFront = true;

        // 3D model settings
        private bool _modelColour = true;
        private bool _applyColorMask = true;
        private int _modelTexMax = 1024;
        private RigidMotionMode _rigidMotionMode = RigidMotionMode.NONE;
        private float _turnAngleDeg = 90f;

        // Picture settings
        private PictureCameraMode _cameraMode = PictureCameraMode.VIEWPORT;
        private int _renderSize = 1024;

        // Sequence settings
        private SequenceSourceMode _seqSource = SequenceSourceMode.TURNTABLE;
        private int _seqFrames = 12;
        private int _seqSize = 512;
        private float _seqTiltDeg = 8f;
        private bool _seqColour = false;
        private float _seqTurntableSpanDeg = 60f;

        // Runtime sync tracking
        private bool _isBusy = false;
        private float _nextProbeAt = 0f;
        private float _dirtySince = -1f;
        private string _lastSig = null;
        private int _liveCount = 0;

        private void Awake()
        {
            _cfgToggleKey = Config.Bind("General", "ToggleKey", KeyCode.F10, "Show/Hide Discratcher Bridge window");
            _cfgBridgeUrl = Config.Bind("Bridge", "BridgeUrl", DefaultBridgeUrl, "Fallback Discratcher loopback URL");
            _cfgWinX = Config.Bind("UI", "WindowX", 24f, "Window X position");
            _cfgWinY = Config.Bind("UI", "WindowY", 24f, "Window Y position");
            _winRect.x = _cfgWinX.Value;
            _winRect.y = _cfgWinY.Value;

            string discovered = DiscoverBridgeUrl();
            if (!string.IsNullOrEmpty(discovered)) _cfgBridgeUrl.Value = discovered;
            Logger.LogInfo("Discratcher Koikatsu Bridge loaded. Press " + _cfgToggleKey.Value + " to open panel.");
        }

        private void OnDestroy()
        {
            _liveSyncEnabled = false;
            _cfgWinX.Value = _winRect.x;
            _cfgWinY.Value = _winRect.y;
            Config.Save();
        }

        private void Update()
        {
            if (Input.GetKeyDown(_cfgToggleKey.Value))
            {
                _uiOpen = !_uiOpen;
            }
            if (!_liveSyncEnabled || _isBusy) return;

            float now = Time.realtimeSinceStartup;
            if (now >= _nextProbeAt)
            {
                _nextProbeAt = now + 0.25f;
                string sig = ComputeWorkspaceSignature();
                if (_lastSig != null && sig != _lastSig)
                {
                    _dirtySince = now;
                }
                _lastSig = sig;
            }

            if (_dirtySince >= 0f && (now - _dirtySince) >= _liveDebounceSec)
            {
                _dirtySince = -1f;
                StartCoroutine(RunLiveTickCoroutine());
            }
        }

        private void OnGUI()
        {
            if (!_uiOpen) return;
            _winRect = GUI.Window(47829, _winRect, DrawWindow, "Discratcher Koikatsu Bridge (F10)");
        }

        private void DrawWindow(int id)
        {
            _scroll = GUILayout.BeginScrollView(_scroll);

            // Live Workspace Sync
            GUILayout.BeginVertical("box");
            GUILayout.Label("Live Workspace Sync / 工作区实时联动");
            GUI.backgroundColor = _liveSyncEnabled ? Color.green : Color.white;
            string toggleLabel = _liveSyncEnabled ? "Stop Live Sync / 停止实时联动" : "Start Live Sync / 开启实时联动";
            if (GUILayout.Button(toggleLabel))
            {
                _liveSyncEnabled = !_liveSyncEnabled;
                if (_liveSyncEnabled)
                {
                    _lastSig = ComputeWorkspaceSignature();
                    _dirtySince = Time.realtimeSinceStartup;
                    _liveStatus = "Live sync armed...";
                }
                else
                {
                    _dirtySince = -1f;
                    _liveStatus = "Live sync paused";
                }
            }
            GUI.backgroundColor = Color.white;
            _liveMode = (LiveMode)GUILayout.Toolbar((int)_liveMode, new string[] { "3D Model", "Picture", "Sequence" });
            GUILayout.Label("Debounce / 防抖: " + _liveDebounceSec.ToString("0.0", CultureInfo.InvariantCulture) + " s");
            _liveDebounceSec = GUILayout.HorizontalSlider(_liveDebounceSec, 0.3f, 5.0f);
            if (!string.IsNullOrEmpty(_liveStatus)) GUILayout.Label(_liveStatus);
            GUILayout.EndVertical();

            // Connection
            GUILayout.BeginVertical("box");
            GUILayout.Label("Bridge / 桥接连接");
            _cfgBridgeUrl.Value = GUILayout.TextField(_cfgBridgeUrl.Value);
            _updateLinkedItem = GUILayout.Toggle(_updateLinkedItem, "Update Existing Linked Item / 原位更新联动对象");
            if (GUILayout.Button("Check Bridge / 检测连接")) CheckBridge();
            if (!string.IsNullOrEmpty(_statusText)) GUILayout.Label(_statusText);
            GUILayout.EndVertical();

            // Targets
            GUILayout.BeginVertical("box");
            GUILayout.Label("Targets / 目标范围与朝向");
            _scope = (ExportScope)GUILayout.Toolbar((int)_scope, new string[] { "Selected", "All Charas", "Scene" });
            _alignFront = GUILayout.Toggle(_alignFront, "Align Front to Viewer / 正面朝向观察者");
            GUILayout.EndVertical();

            // 3D Model
            GUILayout.BeginVertical("box");
            GUILayout.Label("3D Model / 三维模型 (GLB)");
            _modelColour = GUILayout.Toggle(_modelColour, "Colour Mode / 彩色光栅");
            _applyColorMask = GUILayout.Toggle(_applyColorMask, "Composite _ColorMask Tint / 合并染色遮罩");
            GUILayout.BeginHorizontal();
            GUILayout.Label("Max Tex: " + _modelTexMax + "px");
            if (GUILayout.Button("512")) _modelTexMax = 512;
            if (GUILayout.Button("1024")) _modelTexMax = 1024;
            GUILayout.EndHorizontal();
            GUILayout.Label("Rigid Motion / 刚体动画:");
            _rigidMotionMode = (RigidMotionMode)GUILayout.Toolbar((int)_rigidMotionMode, new string[] { "None", "Turntable", "Timeline" });
            if (_rigidMotionMode == RigidMotionMode.TURNTABLE)
            {
                GUILayout.Label("Spin Angle: " + Mathf.RoundToInt(_turnAngleDeg) + " deg");
                _turnAngleDeg = GUILayout.HorizontalSlider(_turnAngleDeg, 15f, 360f);
            }
            GUI.enabled = !_isBusy;
            if (GUILayout.Button("Send 3D Model / 发送三维模型"))
            {
                StartCoroutine(ExportAndSendModelCoroutine(_updateLinkedItem, true, false));
            }
            GUI.enabled = true;
            GUILayout.EndVertical();

            // Picture
            GUILayout.BeginVertical("box");
            GUILayout.Label("Picture / 透明渲染图 (PNG)");
            _cameraMode = (PictureCameraMode)GUILayout.Toolbar((int)_cameraMode, new string[] { "Viewport", "Auto Front" });
            GUILayout.Label("Render Size: " + _renderSize + " px");
            _renderSize = Mathf.RoundToInt(GUILayout.HorizontalSlider(_renderSize, 256f, 2048f) / 64f) * 64;
            GUI.enabled = !_isBusy;
            if (GUILayout.Button("Send Picture / 发送透明渲染图"))
            {
                StartCoroutine(ExportAndSendPictureCoroutine(_updateLinkedItem, true, false));
            }
            GUI.enabled = true;
            GUILayout.EndVertical();

            // Sequence
            GUILayout.BeginVertical("box");
            GUILayout.Label("Sequence / 序列帧动画");
            _seqSource = (SequenceSourceMode)GUILayout.Toolbar((int)_seqSource, new string[] { "Timeline", "Animator", "Turntable" });
            GUILayout.Label("Frames: " + _seqFrames + " | Size: " + _seqSize + "px | Tilt: " + _seqTiltDeg.ToString("0.0", CultureInfo.InvariantCulture) + " deg");
            _seqFrames = Mathf.RoundToInt(GUILayout.HorizontalSlider(_seqFrames, 4f, 40f));
            _seqSize = Mathf.RoundToInt(GUILayout.HorizontalSlider(_seqSize, 256f, 1024f) / 64f) * 64;
            _seqTiltDeg = Mathf.Round(GUILayout.HorizontalSlider(_seqTiltDeg, 2f, 30f) * 2f) * 0.5f;
            if (_seqSource == SequenceSourceMode.TURNTABLE)
            {
                GUILayout.Label("Orbit Span: " + Mathf.RoundToInt(_seqTurntableSpanDeg) + " deg");
                _seqTurntableSpanDeg = GUILayout.HorizontalSlider(_seqTurntableSpanDeg, 10f, 180f);
            }
            _seqColour = GUILayout.Toggle(_seqColour, "Sequence Colour / 彩色序列");
            GUI.enabled = !_isBusy;
            if (GUILayout.Button("Send Sequence / 发送序列帧"))
            {
                StartCoroutine(ExportAndSendSequenceCoroutine(_updateLinkedItem, true, false));
            }
            GUI.enabled = true;
            GUILayout.EndVertical();

            GUILayout.EndScrollView();
            GUI.DragWindow(new Rect(0f, 0f, 10000f, 22f));
        }

        private string ComputeWorkspaceSignature()
        {
            StringBuilder sb = new StringBuilder(256);
            sb.Append((int)_scope).Append('|');
            sb.Append((int)_liveMode).Append('|');
            Camera cam = Camera.main;
            if (cam != null && (_liveMode == LiveMode.PICTURE || _liveMode == LiveMode.SEQUENCE))
            {
                Vector3 cp = cam.transform.position;
                Vector3 ce = cam.transform.eulerAngles;
                sb.AppendFormat(CultureInfo.InvariantCulture, "C:{0:F2},{1:F2},{2:F2},{3:F1},{4:F1},{5:F1},{6:F1}|",
                    cp.x, cp.y, cp.z, ce.x, ce.y, ce.z, cam.fieldOfView);
            }
            List<GameObject> roots;
            string dummyName;
            Animator dummyAnim;
            GameReflection.CollectTargets(_scope, out roots, out dummyName, out dummyAnim);
            for (int i = 0; i < roots.Count; i++)
            {
                GameObject r = roots[i];
                if (r == null) continue;
                Vector3 p = r.transform.position;
                Vector3 e = r.transform.eulerAngles;
                Vector3 s = r.transform.localScale;
                sb.AppendFormat(CultureInfo.InvariantCulture, "R{0}:{1:F3},{2:F3},{3:F3},{4:F1},{5:F1},{6:F1},{7:F2}|",
                    r.GetInstanceID(), p.x, p.y, p.z, e.x, e.y, e.z, s.x);
                Renderer[] rends = r.GetComponentsInChildren<Renderer>(false);
                sb.Append(rends.Length).Append(';');
                if (rends.Length > 0)
                {
                    Bounds b = rends[0].bounds;
                    sb.AppendFormat(CultureInfo.InvariantCulture, "{0:F2},{1:F2},{2:F2}|", b.center.x, b.center.y, b.size.y);
                }
            }
            float dur, pt;
            bool playing;
            if (GameReflection.IsTimelineAvailable(out dur, out pt, out playing))
            {
                sb.AppendFormat(CultureInfo.InvariantCulture, "TL:{0:F2},{1:F2}|", dur, playing ? 0f : pt);
            }
            return sb.ToString();
        }

        private IEnumerator RunLiveTickCoroutine()
        {
            if (_liveMode == LiveMode.MODEL)
            {
                yield return StartCoroutine(ExportAndSendModelCoroutine(true, false, true));
            }
            else if (_liveMode == LiveMode.PICTURE)
            {
                yield return StartCoroutine(ExportAndSendPictureCoroutine(true, false, true));
            }
            else
            {
                yield return StartCoroutine(ExportAndSendSequenceCoroutine(true, false, true));
            }
        }

        private static string SanitizeFileName(string raw)
        {
            if (string.IsNullOrEmpty(raw)) return "koikatsu_export";
            string cleaned = Regex.Replace(raw.Trim(), @"[^A-Za-z0-9._-]+", "_").Trim('.', '_', '-');
            return string.IsNullOrEmpty(cleaned) ? "koikatsu_export" : cleaned;
        }

        private string ResolveBridgeUrl()
        {
            string cur = (_cfgBridgeUrl.Value ?? "").Trim().TrimEnd('/');
            if (string.IsNullOrEmpty(cur) || cur == DefaultBridgeUrl)
            {
                string disc = DiscoverBridgeUrl();
                if (!string.IsNullOrEmpty(disc)) return disc;
            }
            return string.IsNullOrEmpty(cur) ? DefaultBridgeUrl : cur;
        }

        private static string DiscoverBridgeUrl()
        {
            try
            {
                string appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
                string bridgeFile = Path.Combine(appData, "dev.popcornboom.discratcher");
                bridgeFile = Path.Combine(bridgeFile, "bridge.json");
                if (!File.Exists(bridgeFile)) return null;
                string txt = File.ReadAllText(bridgeFile, Encoding.UTF8);
                Match m = Regex.Match(txt, "\"port\"\\s*:\\s*(\\d+)");
                if (m.Success)
                {
                    int port = int.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                    if (port >= 1 && port <= 65535) return "http://127.0.0.1:" + port.ToString(CultureInfo.InvariantCulture);
                }
            }
            catch { }
            return null;
        }

        private void CheckBridge()
        {
            string url = DiscoverBridgeUrl() ?? ResolveBridgeUrl();
            _cfgBridgeUrl.Value = url;
            ThreadPool.QueueUserWorkItem(delegate
            {
                try
                {
                    HttpWebRequest req = (HttpWebRequest)WebRequest.Create(url + "/health");
                    req.Method = "GET";
                    req.Timeout = 3000;
                    using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                    using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                    {
                        string body = sr.ReadToEnd();
                        Match vm = Regex.Match(body, "\"version\"\\s*:\\s*\"([^\"]+)\"");
                        string ver = vm.Success ? vm.Groups[1].Value : "?";
                        _statusText = "Connected v" + ver + " (" + url + ")";
                    }
                }
                catch (Exception ex)
                {
                    _statusText = "Offline: " + ex.Message;
                }
            });
        }

        private void PostImportAsync(string url, string endpoint, string jsonPayload, string tmpDir, bool isLive, string modeLabel)
        {
            ThreadPool.QueueUserWorkItem(delegate
            {
                try
                {
                    byte[] bodyBytes = Encoding.UTF8.GetBytes(jsonPayload);
                    HttpWebRequest req = (HttpWebRequest)WebRequest.Create(url + endpoint);
                    req.Method = "POST";
                    req.ContentType = "application/json; charset=utf-8";
                    req.ContentLength = bodyBytes.Length;
                    req.Timeout = 60000;
                    using (Stream rs = req.GetRequestStream())
                    {
                        rs.Write(bodyBytes, 0, bodyBytes.Length);
                    }
                    using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                    using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                    {
                        sr.ReadToEnd();
                    }
                    if (isLive)
                    {
                        _liveCount++;
                        _liveStatus = "Live #" + _liveCount + " · " + DateTime.Now.ToString("HH:mm:ss", CultureInfo.InvariantCulture) + " (" + modeLabel + ")";
                    }
                    else
                    {
                        _statusText = "Sent " + modeLabel + " (" + DateTime.Now.ToString("HH:mm:ss", CultureInfo.InvariantCulture) + ")";
                    }
                }
                catch (Exception ex)
                {
                    if (isLive) _liveStatus = "Live error: " + ex.Message;
                    else _statusText = "Send failed: " + ex.Message;
                    Logger.LogWarning("Bridge POST " + endpoint + " failed: " + ex);
                }
                finally
                {
                    try
                    {
                        if (!string.IsNullOrEmpty(tmpDir) && Directory.Exists(tmpDir))
                        {
                            Directory.Delete(tmpDir, true);
                        }
                    }
                    catch { }
                }
            });
        }

        private static bool ShouldSkipRenderer(Renderer r)
        {
            if (r == null || !r.enabled || !r.gameObject.activeInHierarchy) return true;
            int layer = r.gameObject.layer;
            int colLayer = LayerMask.NameToLayer("Studio/Col");
            int uiLayer = LayerMask.NameToLayer("UI");
            if ((colLayer >= 0 && layer == colLayer) || (uiLayer >= 0 && layer == uiLayer)) return true;
            string low = r.gameObject.name.ToLowerInvariant();
            for (int i = 0; i < IgnoredNameTokens.Length; i++)
            {
                if (low.Contains(IgnoredNameTokens[i])) return true;
            }
            return false;
        }

        private static bool ShouldSkipMaterial(Material mat)
        {
            if (mat == null || mat.shader == null) return false;
            string s = (mat.shader.name ?? "").ToLowerInvariant();
            return s.Contains("outline") || s.Contains("shadowcast") || s.Contains("collider") || s.Contains("hidden");
        }

        private static Texture2D ReadTextureReadable(Texture tex, int maxEdge)
        {
            if (tex == null || tex.width <= 0 || tex.height <= 0) return null;
            int w = tex.width;
            int h = tex.height;
            int longEdge = Math.Max(w, h);
            if (maxEdge > 0 && longEdge > maxEdge)
            {
                float scale = (float)maxEdge / (float)longEdge;
                w = Math.Max(1, Mathf.RoundToInt(w * scale));
                h = Math.Max(1, Mathf.RoundToInt(h * scale));
            }
            RenderTexture prev = RenderTexture.active;
            RenderTexture rt = RenderTexture.GetTemporary(w, h, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            try
            {
                Graphics.Blit(tex, rt);
                RenderTexture.active = rt;
                Texture2D outTex = new Texture2D(w, h, TextureFormat.RGBA32, false);
                outTex.ReadPixels(new Rect(0f, 0f, w, h), 0, 0);
                outTex.Apply(false, false);
                return outTex;
            }
            finally
            {
                RenderTexture.active = prev;
                RenderTexture.ReleaseTemporary(rt);
            }
        }

        private static byte[] ExtractMaterialPng(Material mat, int maxTexEdge, bool useColorMask, out float[] baseColorFactor)
        {
            baseColorFactor = new float[] { 1f, 1f, 1f, 1f };
            Color c1 = mat != null && mat.HasProperty("_Color") ? mat.GetColor("_Color") : Color.white;
            if (mat == null) return null;

            Texture mainTex = null;
            if (mat.HasProperty("_MainTex")) mainTex = mat.GetTexture("_MainTex");
            if (mainTex == null && mat.HasProperty("_DetailMainTex")) mainTex = mat.GetTexture("_DetailMainTex");
            if (mainTex == null)
            {
                Color lin = c1.linear;
                baseColorFactor = new float[] { lin.r, lin.g, lin.b, 1f };
                return null;
            }

            Texture2D mainReadable = null;
            Texture2D maskReadable = null;
            try
            {
                mainReadable = ReadTextureReadable(mainTex, maxTexEdge);
                if (mainReadable == null) return null;

                Texture maskTex = (useColorMask && mat.HasProperty("_ColorMask") && mat.HasProperty("_Color2"))
                    ? mat.GetTexture("_ColorMask")
                    : null;

                if (maskTex != null)
                {
                    Color c2 = mat.HasProperty("_Color2") ? mat.GetColor("_Color2") : Color.white;
                    Color c3 = mat.HasProperty("_Color3") ? mat.GetColor("_Color3") : Color.white;
                    maskReadable = ReadTextureReadable(maskTex, Math.Max(mainReadable.width, mainReadable.height));
                    if (maskReadable != null && maskReadable.width == mainReadable.width && maskReadable.height == mainReadable.height)
                    {
                        Color[] srcPx = mainReadable.GetPixels();
                        Color[] maskPx = maskReadable.GetPixels();
                        for (int i = 0; i < srcPx.Length; i++)
                        {
                            Color m = maskPx[i];
                            float sum = m.r + m.g + m.b;
                            if (sum > 0.01f)
                            {
                                float baseW = Mathf.Clamp01(1f - sum);
                                Color tint = new Color(
                                    baseW + c1.r * m.r + c2.r * m.g + c3.r * m.b,
                                    baseW + c1.g * m.r + c2.g * m.g + c3.g * m.b,
                                    baseW + c1.b * m.r + c2.b * m.g + c3.b * m.b,
                                    1f
                                );
                                srcPx[i].r *= tint.r;
                                srcPx[i].g *= tint.g;
                                srcPx[i].b *= tint.b;
                            }
                        }
                        mainReadable.SetPixels(srcPx);
                        mainReadable.Apply(false, false);
                        baseColorFactor = new float[] { 1f, 1f, 1f, 1f };
                    }
                }
                else
                {
                    Color lin = c1.linear;
                    baseColorFactor = new float[] { lin.r, lin.g, lin.b, 1f };
                }

                return GameReflection.EncodeToPng(mainReadable);
            }
            catch
            {
                return null;
            }
            finally
            {
                if (mainReadable != null) UnityEngine.Object.Destroy(mainReadable);
                if (maskReadable != null) UnityEngine.Object.Destroy(maskReadable);
            }
        }

        private string BuildMotionJson(List<GameObject> roots)
        {
            if (_rigidMotionMode == RigidMotionMode.NONE) return "null";
            List<string> rows = new List<string>(25);
            if (_rigidMotionMode == RigidMotionMode.TIMELINE)
            {
                float dur, pt;
                bool wasPlaying;
                if (!GameReflection.IsTimelineAvailable(out dur, out pt, out wasPlaying) || roots.Count == 0)
                {
                    return "null";
                }
                Transform tr = roots[0].transform;
                Vector3 basePos = tr.position;
                Quaternion baseInvRot = Quaternion.Inverse(tr.rotation);
                GameReflection.SetTimelinePlaying(false);
                try
                {
                    for (int i = 0; i < 25; i++)
                    {
                        float t = dur * ((float)i / 24f);
                        GameReflection.SeekTimeline(t);
                        Vector3 dPos = (tr.position - basePos) * 20f;
                        Quaternion dRot = baseInvRot * tr.rotation;
                        Matrix4x4 m = Matrix4x4.TRS(new Vector3(-dPos.x, dPos.y, dPos.z), new Quaternion(dRot.x, -dRot.y, -dRot.z, dRot.w), Vector3.one);
                        rows.Add(FormatMatrixRow(m));
                    }
                }
                finally
                {
                    GameReflection.SeekTimeline(pt);
                    GameReflection.SetTimelinePlaying(wasPlaying);
                }
            }
            else
            {
                for (int i = 0; i < 25; i++)
                {
                    float frac = (float)i / 24f;
                    float deg = _turnAngleDeg * (frac - 0.5f);
                    float rad = deg * Mathf.Deg2Rad;
                    float s = Mathf.Sin(rad);
                    float c = Mathf.Cos(rad);
                    rows.Add(string.Format(CultureInfo.InvariantCulture,
                        "[{0},0,{1},0, 0,1,0,0, {2},0,{3},0, 0,0,0,1]",
                        FmtJ(c), FmtJ(s), FmtJ(-s), FmtJ(c)));
                }
            }
            return "{\"preset\":\"custom\",\"matrix\":[],\"vars\":[],\"samples\":[" + string.Join(",", rows.ToArray()) + "]}";
        }

        private static string FmtJ(float v)
        {
            if (float.IsNaN(v) || float.IsInfinity(v)) v = 0f;
            return v.ToString("0.######", CultureInfo.InvariantCulture);
        }

        private static string FormatMatrixRow(Matrix4x4 m)
        {
            return string.Format(CultureInfo.InvariantCulture,
                "[{0},{1},{2},{3},{4},{5},{6},{7},{8},{9},{10},{11},{12},{13},{14},{15}]",
                FmtJ(m.m00), FmtJ(m.m01), FmtJ(m.m02), FmtJ(m.m03),
                FmtJ(m.m10), FmtJ(m.m11), FmtJ(m.m12), FmtJ(m.m13),
                FmtJ(m.m20), FmtJ(m.m21), FmtJ(m.m22), FmtJ(m.m23),
                FmtJ(m.m30), FmtJ(m.m31), FmtJ(m.m32), FmtJ(m.m33));
        }

        private IEnumerator ExportAndSendModelCoroutine(bool liveUpdate, bool focusWindow, bool isLiveTick)
        {
            _isBusy = true;
            yield return null;

            string tmpDir = null;
            try
            {
                List<GameObject> roots;
                string baseName;
                Animator dummyAnim;
                GameReflection.CollectTargets(_scope, out roots, out baseName, out dummyAnim);
                if (roots.Count == 0)
                {
                    if (isLiveTick) _liveStatus = "No Koikatsu target found";
                    else _statusText = "No Koikatsu character or object found";
                    yield break;
                }

                List<GlbPrimitiveData> primitives = new List<GlbPrimitiveData>();
                List<GlbMaterialData> materials = new List<GlbMaterialData>();
                Dictionary<int, int> matCache = new Dictionary<int, int>();
                int texMax = isLiveTick ? Math.Min(_modelTexMax, 512) : _modelTexMax;

                // Build root centering & viewer-facing alignment transform
                Vector3 center = roots[0].transform.position;
                if (roots.Count > 1)
                {
                    Vector3 sum = Vector3.zero;
                    for (int i = 0; i < roots.Count; i++) sum += roots[i].transform.position;
                    center = sum / roots.Count;
                }
                Quaternion alignRot = _alignFront
                    ? Quaternion.Euler(0f, -roots[0].transform.eulerAngles.y, 0f)
                    : Quaternion.identity;
                Matrix4x4 worldToLocalAligned = Matrix4x4.Rotate(alignRot) * Matrix4x4.Translate(-center);

                for (int rIdx = 0; rIdx < roots.Count; rIdx++)
                {
                    Renderer[] renderers = roots[rIdx].GetComponentsInChildren<Renderer>(false);
                    for (int i = 0; i < renderers.Length; i++)
                    {
                        Renderer rend = renderers[i];
                        if (ShouldSkipRenderer(rend)) continue;

                        Mesh srcMesh = null;
                        bool destroyMesh = false;
                        Matrix4x4 l2w;
                        SkinnedMeshRenderer smr = rend as SkinnedMeshRenderer;
                        if (smr != null && smr.sharedMesh != null)
                        {
                            srcMesh = new Mesh();
                            smr.BakeMesh(srcMesh);
                            destroyMesh = true;
                            l2w = worldToLocalAligned * Matrix4x4.TRS(smr.transform.position, smr.transform.rotation, Vector3.one);
                        }
                        else
                        {
                            MeshFilter mf = rend.GetComponent<MeshFilter>();
                            if (mf == null || mf.sharedMesh == null) continue;
                            srcMesh = mf.sharedMesh;
                            l2w = worldToLocalAligned * rend.transform.localToWorldMatrix;
                        }

                        try
                        {
                            Vector3[] verts = srcMesh.vertices;
                            if (verts == null || verts.Length == 0) continue;
                            Vector3[] norms = srcMesh.normals;
                            Vector2[] uvs = srcMesh.uv;
                            Matrix4x4 nMat = l2w.inverse.transpose;
                            Material[] sharedMats = rend.sharedMaterials;
                            int subCount = Math.Min(srcMesh.subMeshCount, sharedMats != null ? sharedMats.Length : 1);

                            for (int s = 0; s < subCount; s++)
                            {
                                Material mat = (sharedMats != null && s < sharedMats.Length) ? sharedMats[s] : null;
                                if (ShouldSkipMaterial(mat)) continue;
                                int[] tris = srcMesh.GetTriangles(s);
                                if (tris == null || tris.Length < 3) continue;

                                int matKey = mat != null ? mat.GetInstanceID() : -1;
                                int matIdx;
                                if (!matCache.TryGetValue(matKey, out matIdx))
                                {
                                    GlbMaterialData mData = new GlbMaterialData();
                                    float[] factor;
                                    mData.PngBytes = ExtractMaterialPng(mat, texMax, _applyColorMask, out factor);
                                    mData.BaseColorFactor = factor;
                                    matIdx = materials.Count;
                                    materials.Add(mData);
                                    matCache[matKey] = matIdx;
                                }

                                // Compact only vertices referenced by this submesh into GLB right-handed frame
                                Dictionary<int, int> remap = new Dictionary<int, int>();
                                List<Vector3> outPos = new List<Vector3>();
                                List<Vector3> outNorm = new List<Vector3>();
                                List<Vector2> outUv = new List<Vector2>();
                                int[] outIdx = new int[tris.Length];

                                for (int t = 0; t < tris.Length; t += 3)
                                {
                                    int[] triVerts = new int[] { tris[t], tris[t + 2], tris[t + 1] }; // Flip winding on -X reflection
                                    for (int k = 0; k < 3; k++)
                                    {
                                        int vi = triVerts[k];
                                        int mapped;
                                        if (!remap.TryGetValue(vi, out mapped))
                                        {
                                            mapped = outPos.Count;
                                            remap[vi] = mapped;
                                            Vector3 wp = l2w.MultiplyPoint3x4(verts[vi]);
                                            outPos.Add(new Vector3(-wp.x, wp.y, wp.z));
                                            if (norms != null && vi < norms.Length)
                                            {
                                                Vector3 wn = nMat.MultiplyVector(norms[vi]).normalized;
                                                outNorm.Add(new Vector3(-wn.x, wn.y, wn.z));
                                            }
                                            else
                                            {
                                                outNorm.Add(Vector3.forward);
                                            }
                                            if (uvs != null && vi < uvs.Length)
                                            {
                                                Vector2 u = uvs[vi];
                                                outUv.Add(new Vector2(u.x, 1.0f - u.y));
                                            }
                                            else
                                            {
                                                outUv.Add(Vector2.zero);
                                            }
                                        }
                                        outIdx[t + k] = mapped;
                                    }
                                }

                                GlbPrimitiveData prim = new GlbPrimitiveData();
                                prim.Positions = outPos.ToArray();
                                prim.Normals = outNorm.ToArray();
                                prim.UVs = outUv.ToArray();
                                prim.Indices = outIdx;
                                prim.MaterialIndex = matIdx;
                                primitives.Add(prim);
                            }
                        }
                        finally
                        {
                            if (destroyMesh && srcMesh != null) UnityEngine.Object.Destroy(srcMesh);
                        }
                    }
                }

                byte[] glbBytes;
                if (!GlbExporter.BuildGlb(primitives, materials, out glbBytes))
                {
                    if (isLiveTick) _liveStatus = "Empty mesh in Koikatsu target";
                    else _statusText = "No exportable mesh triangles found";
                    yield break;
                }

                tmpDir = Path.Combine(Path.GetTempPath(), "discratcher_kks_" + Guid.NewGuid().ToString("N").Substring(0, 8));
                Directory.CreateDirectory(tmpDir);
                string glbPath = Path.Combine(tmpDir, SanitizeFileName(baseName) + ".glb");
                File.WriteAllBytes(glbPath, glbBytes);

                string motionJson = BuildMotionJson(roots);
                bool hasMotion = motionJson != "null";
                StringBuilder sb = new StringBuilder();
                sb.Append("{");
                sb.Append("\"path\":\"").Append(EscapeJsonSimple(glbPath)).Append("\",");
                sb.Append("\"name\":\"").Append(EscapeJsonSimple(baseName)).Append("\",");
                sb.Append("\"colour\":").Append(_modelColour ? "true" : "false").Append(",");
                sb.Append("\"mode\":\"").Append(hasMotion ? "transform" : "real").Append("\",");
                sb.Append("\"tiltDeg\":").Append(hasMotion ? "8.0" : "0.0").Append(",");
                sb.Append("\"motion\":").Append(motionJson).Append(",");
                sb.Append("\"liveUpdate\":").Append(liveUpdate ? "true" : "false").Append(",");
                sb.Append("\"focusWindow\":").Append(focusWindow ? "true" : "false");
                if (liveUpdate)
                {
                    sb.Append(",\"sourceKey\":\"koikatsu:live:model:").Append(_scope.ToString()).Append("\"");
                }
                sb.Append("}");

                string url = ResolveBridgeUrl();
                PostImportAsync(url, "/import/model", sb.ToString(), tmpDir, isLiveTick, "model: " + baseName);
                tmpDir = null; // owned by background HTTP thread now
            }
            finally
            {
                if (!string.IsNullOrEmpty(tmpDir) && Directory.Exists(tmpDir))
                {
                    try { Directory.Delete(tmpDir, true); } catch { }
                }
                _dirtySince = -1f;
                _isBusy = false;
            }
        }

        private static string EscapeJsonSimple(string s)
        {
            if (s == null) return "";
            return s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "").Replace("\n", " ");
        }

        private static Bounds ComputeTargetsBounds(List<GameObject> roots, out bool hasBounds)
        {
            Bounds total = new Bounds(Vector3.zero, Vector3.one);
            hasBounds = false;
            for (int r = 0; r < roots.Count; r++)
            {
                Renderer[] rends = roots[r].GetComponentsInChildren<Renderer>(false);
                for (int i = 0; i < rends.Length; i++)
                {
                    if (ShouldSkipRenderer(rends[i])) continue;
                    if (!hasBounds)
                    {
                        total = rends[i].bounds;
                        hasBounds = true;
                    }
                    else
                    {
                        total.Encapsulate(rends[i].bounds);
                    }
                }
            }
            return total;
        }

        private static Camera CreateCaptureCamera(List<GameObject> roots, PictureCameraMode camMode, out GameObject camGo)
        {
            Camera main = Camera.main;
            camGo = new GameObject("__DiscratcherCaptureCam");
            Camera cam = camGo.AddComponent<Camera>();
            if (main != null)
            {
                cam.CopyFrom(main);
            }
            else
            {
                cam.fieldOfView = 30f;
                cam.nearClipPlane = 0.05f;
                cam.farClipPlane = 100f;
            }
            cam.enabled = false;
            cam.allowHDR = false;
            cam.allowMSAA = false;
            int colLayer = LayerMask.NameToLayer("Studio/Col");
            int uiLayer = LayerMask.NameToLayer("UI");
            if (colLayer >= 0) cam.cullingMask &= ~(1 << colLayer);
            if (uiLayer >= 0) cam.cullingMask &= ~(1 << uiLayer);

            if (camMode == PictureCameraMode.AUTO_FRONT || main == null)
            {
                bool hasBounds;
                Bounds b = ComputeTargetsBounds(roots, out hasBounds);
                Vector3 targetCenter = hasBounds ? b.center : Vector3.up * 0.9f;
                Vector3 fwd = (roots != null && roots.Count > 0) ? roots[0].transform.forward : Vector3.forward;
                float ext = hasBounds ? Mathf.Max(b.extents.x, b.extents.y, 0.4f) : 0.8f;
                float dist = (ext * 1.35f) / Mathf.Max(0.1f, Mathf.Tan(cam.fieldOfView * 0.5f * Mathf.Deg2Rad));
                cam.transform.position = targetCenter + fwd * dist;
                cam.transform.LookAt(targetCenter, Vector3.up);
            }
            return cam;
        }

        /// <summary>
        /// Renders a transparent RGBA PNG using black + white dual-background difference matting.
        /// Preserves crisp Koikatsu alpha on hair, eyelashes, skin, and semi-transparent garments.
        /// </summary>
        private static byte[] RenderTransparentPng(Camera cam, int size)
        {
            RenderTexture prevActive = RenderTexture.active;
            RenderTexture prevTarget = cam.targetTexture;
            CameraClearFlags prevFlags = cam.clearFlags;
            Color prevBg = cam.backgroundColor;

            RenderTexture rtBlack = RenderTexture.GetTemporary(size, size, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            RenderTexture rtWhite = RenderTexture.GetTemporary(size, size, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            Texture2D texBlack = new Texture2D(size, size, TextureFormat.RGBA32, false);
            Texture2D texWhite = new Texture2D(size, size, TextureFormat.RGBA32, false);
            Texture2D texOut = new Texture2D(size, size, TextureFormat.RGBA32, false);
            try
            {
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.targetTexture = rtBlack;
                cam.backgroundColor = Color.black;
                cam.Render();
                RenderTexture.active = rtBlack;
                texBlack.ReadPixels(new Rect(0f, 0f, size, size), 0, 0);

                cam.targetTexture = rtWhite;
                cam.backgroundColor = Color.white;
                cam.Render();
                RenderTexture.active = rtWhite;
                texWhite.ReadPixels(new Rect(0f, 0f, size, size), 0, 0);

                Color[] blk = texBlack.GetPixels();
                Color[] wht = texWhite.GetPixels();
                Color[] dst = new Color[blk.Length];
                for (int i = 0; i < blk.Length; i++)
                {
                    float diffR = Mathf.Clamp01(wht[i].r - blk[i].r);
                    float diffG = Mathf.Clamp01(wht[i].g - blk[i].g);
                    float diffB = Mathf.Clamp01(wht[i].b - blk[i].b);
                    float alpha = Mathf.Clamp01(1.0f - (diffR + diffG + diffB) / 3.0f);
                    if (alpha <= 0.004f)
                    {
                        dst[i] = new Color(0f, 0f, 0f, 0f);
                    }
                    else
                    {
                        dst[i] = new Color(
                            Mathf.Clamp01(blk[i].r / alpha),
                            Mathf.Clamp01(blk[i].g / alpha),
                            Mathf.Clamp01(blk[i].b / alpha),
                            alpha
                        );
                    }
                }
                texOut.SetPixels(dst);
                texOut.Apply(false, false);
                return GameReflection.EncodeToPng(texOut);
            }
            finally
            {
                cam.targetTexture = prevTarget;
                cam.clearFlags = prevFlags;
                cam.backgroundColor = prevBg;
                RenderTexture.active = prevActive;
                RenderTexture.ReleaseTemporary(rtBlack);
                RenderTexture.ReleaseTemporary(rtWhite);
                UnityEngine.Object.Destroy(texBlack);
                UnityEngine.Object.Destroy(texWhite);
                UnityEngine.Object.Destroy(texOut);
            }
        }

        private IEnumerator ExportAndSendPictureCoroutine(bool liveUpdate, bool focusWindow, bool isLiveTick)
        {
            _isBusy = true;
            yield return new WaitForEndOfFrame();

            GameObject camGo = null;
            string tmpDir = null;
            try
            {
                List<GameObject> roots;
                string baseName;
                Animator dummyAnim;
                GameReflection.CollectTargets(_scope, out roots, out baseName, out dummyAnim);

                int size = isLiveTick ? Math.Min(_renderSize, 512) : _renderSize;
                PictureCameraMode camMode = isLiveTick ? PictureCameraMode.VIEWPORT : _cameraMode;
                Camera cam = CreateCaptureCamera(roots, camMode, out camGo);
                byte[] pngBytes = RenderTransparentPng(cam, size);
                if (pngBytes == null || pngBytes.Length == 0)
                {
                    if (isLiveTick) _liveStatus = "Picture PNG encode failed";
                    else _statusText = "Picture PNG encode failed";
                    yield break;
                }

                tmpDir = Path.Combine(Path.GetTempPath(), "discratcher_kkspic_" + Guid.NewGuid().ToString("N").Substring(0, 8));
                Directory.CreateDirectory(tmpDir);
                string pngPath = Path.Combine(tmpDir, SanitizeFileName(baseName) + ".png");
                File.WriteAllBytes(pngPath, pngBytes);

                StringBuilder sb = new StringBuilder();
                sb.Append("{");
                sb.Append("\"path\":\"").Append(EscapeJsonSimple(pngPath)).Append("\",");
                sb.Append("\"name\":\"").Append(EscapeJsonSimple(baseName)).Append("\",");
                sb.Append("\"colour\":true,");
                sb.Append("\"liveUpdate\":").Append(liveUpdate ? "true" : "false").Append(",");
                sb.Append("\"focusWindow\":").Append(focusWindow ? "true" : "false");
                if (liveUpdate)
                {
                    sb.Append(",\"sourceKey\":\"koikatsu:live:picture\"");
                }
                sb.Append("}");

                string url = ResolveBridgeUrl();
                PostImportAsync(url, "/import/picture", sb.ToString(), tmpDir, isLiveTick, "picture: " + baseName);
                tmpDir = null;
            }
            finally
            {
                if (camGo != null) UnityEngine.Object.Destroy(camGo);
                if (!string.IsNullOrEmpty(tmpDir) && Directory.Exists(tmpDir))
                {
                    try { Directory.Delete(tmpDir, true); } catch { }
                }
                _dirtySince = -1f;
                _isBusy = false;
            }
        }

        private IEnumerator ExportAndSendSequenceCoroutine(bool liveUpdate, bool focusWindow, bool isLiveTick)
        {
            _isBusy = true;
            yield return new WaitForEndOfFrame();

            GameObject camGo = null;
            string tmpDir = null;
            bool restoreTimeline = false;
            float tlDur = 0f, tlPrevTime = 0f;
            bool tlWasPlaying = false;
            Animator anim = null;
            float prevAnimSpeed = 1f;
            float prevAnimNormTime = 0f;
            int animStateHash = 0;

            try
            {
                List<GameObject> roots;
                string baseName;
                GameReflection.CollectTargets(_scope, out roots, out baseName, out anim);

                int count = Mathf.Clamp(_seqFrames, 4, 40);
                int size = isLiveTick ? Math.Min(_seqSize, 512) : _seqSize;
                SequenceSourceMode src = _seqSource;
                if (src == SequenceSourceMode.TIMELINE && !GameReflection.IsTimelineAvailable(out tlDur, out tlPrevTime, out tlWasPlaying))
                {
                    src = anim != null ? SequenceSourceMode.ANIMATOR : SequenceSourceMode.TURNTABLE;
                }
                else if (src == SequenceSourceMode.ANIMATOR && anim == null)
                {
                    src = SequenceSourceMode.TURNTABLE;
                }

                if (src == SequenceSourceMode.TIMELINE)
                {
                    restoreTimeline = true;
                    GameReflection.SetTimelinePlaying(false);
                }
                else if (src == SequenceSourceMode.ANIMATOR && anim != null)
                {
                    prevAnimSpeed = anim.speed;
                    AnimatorStateInfo st = anim.GetCurrentAnimatorStateInfo(0);
                    animStateHash = st.fullPathHash;
                    prevAnimNormTime = st.normalizedTime % 1.0f;
                    anim.speed = 0f;
                }

                Camera cam = CreateCaptureCamera(roots, PictureCameraMode.VIEWPORT, out camGo);
                Vector3 baseCamPos = cam.transform.position;
                Quaternion baseCamRot = cam.transform.rotation;
                bool hasBounds;
                Bounds b = ComputeTargetsBounds(roots, out hasBounds);
                Vector3 orbitPivot = hasBounds ? b.center : Vector3.up * 0.9f;

                tmpDir = Path.Combine(Path.GetTempPath(), "discratcher_kksseq_" + Guid.NewGuid().ToString("N").Substring(0, 8));
                Directory.CreateDirectory(tmpDir);
                List<string> frameJson = new List<string>(count);

                for (int i = 0; i < count; i++)
                {
                    float frac = count <= 1 ? 0f : (float)i / (float)(count - 1);
                    if (src == SequenceSourceMode.TIMELINE)
                    {
                        GameReflection.SeekTimeline(tlDur * frac);
                        yield return new WaitForEndOfFrame();
                    }
                    else if (src == SequenceSourceMode.ANIMATOR && anim != null)
                    {
                        anim.Play(animStateHash, 0, frac);
                        anim.Update(0f);
                        yield return new WaitForEndOfFrame();
                    }
                    else
                    {
                        float yaw = _seqTurntableSpanDeg * (frac - 0.5f);
                        Quaternion q = Quaternion.AngleAxis(yaw, Vector3.up);
                        cam.transform.position = orbitPivot + q * (baseCamPos - orbitPivot);
                        cam.transform.rotation = q * baseCamRot;
                    }

                    byte[] png = RenderTransparentPng(cam, size);
                    if (png == null || png.Length == 0)
                    {
                        throw new InvalidOperationException("Failed to encode sequence frame " + (i + 1));
                    }
                    string fPath = Path.Combine(tmpDir, string.Format(CultureInfo.InvariantCulture, "frame_{0:D4}.png", i + 1));
                    File.WriteAllBytes(fPath, png);
                    frameJson.Add("\"" + EscapeJsonSimple(fPath) + "\"");
                }

                StringBuilder sb = new StringBuilder();
                sb.Append("{");
                sb.Append("\"frames\":[").Append(string.Join(",", frameJson.ToArray())).Append("],");
                sb.Append("\"name\":\"").Append(EscapeJsonSimple(baseName)).Append("\",");
                sb.Append("\"colour\":").Append(_seqColour ? "true" : "false").Append(",");
                sb.Append("\"tiltDeg\":").Append(FmtJ(_seqTiltDeg)).Append(",");
                sb.Append("\"liveUpdate\":").Append(liveUpdate ? "true" : "false").Append(",");
                sb.Append("\"focusWindow\":").Append(focusWindow ? "true" : "false");
                if (liveUpdate)
                {
                    sb.Append(",\"sourceKey\":\"koikatsu:live:sequence:").Append(_scope.ToString()).Append("\"");
                }
                sb.Append("}");

                string url = ResolveBridgeUrl();
                PostImportAsync(url, "/import/sequence", sb.ToString(), tmpDir, isLiveTick, "sequence (" + count + "f): " + baseName);
                tmpDir = null;
            }
            finally
            {
                if (restoreTimeline)
                {
                    GameReflection.SeekTimeline(tlPrevTime);
                    GameReflection.SetTimelinePlaying(tlWasPlaying);
                }
                if (anim != null && animStateHash != 0)
                {
                    anim.Play(animStateHash, 0, prevAnimNormTime);
                    anim.Update(0f);
                    anim.speed = prevAnimSpeed;
                }
                if (camGo != null) UnityEngine.Object.Destroy(camGo);
                if (!string.IsNullOrEmpty(tmpDir) && Directory.Exists(tmpDir))
                {
                    try { Directory.Delete(tmpDir, true); } catch { }
                }
                _dirtySince = -1f;
                _isBusy = false;
            }
        }
    }
}
