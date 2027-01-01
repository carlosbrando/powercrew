// `powercrew unity` runs this inside the open Editor. Question and answer are files, so nothing depends on how the tool
// prints what a method gives back.
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class PowercrewReady
{
    public static void Look()
    {
        string[] ask = File.ReadAllLines(Path.Combine(Application.dataPath, "../Library/Powercrew/ask"));
        bool plays = EditorApplication.isPlayingOrWillChangePlaymode;
        if (plays)
        {
            EditorApplication.ExitPlaymode();
        }

        bool busy = plays || EditorApplication.isCompiling || EditorApplication.isUpdating || Tests();
        string version = EditorUtility.scriptCompilationFailed ? "that does not compile" : Version();
        if (!busy && version == ask[1])
        {
            // The open scene can still be that of another version. This Editor has no window, so nobody works on it.
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
#if UNITY_2022_2_OR_NEWER
            // A new Editor has a game view of 640 by 480, where the screens of a game do not fit.
            PlayModeWindow.SetCustomRenderingResolution(1920, 1080, "Powercrew");
#endif
        }

        File.WriteAllLines(ask[0], new[] { version, busy ? "busy" : "quiet" });
    }

    // It was compiled with the rest, so it tells which code is loaded and not which files are there.
    private static string Version()
    {
        Type stamp = AppDomain.CurrentDomain.GetAssemblies().Select(a => a.GetType("PowercrewStamp")).FirstOrDefault(t => t != null);
        return stamp?.GetField("Version").GetRawConstantValue() as string ?? "none";
    }

    // A project may not have the package for tests, and the question is not public in every version of it.
    private static bool Tests()
    {
        Type api = Type.GetType("UnityEditor.TestTools.TestRunner.Api.TestRunnerApi, UnityEditor.TestRunner");
        MethodInfo active = api?.GetMethod("IsRunActive", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        return active?.Invoke(null, null) as bool? == true;
    }
}
