// `powercrew unity test` runs this inside the open Editor. It comes back at once, and PowercrewDiary writes what happens.
using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.TestTools.TestRunner.Api;
using UnityEngine;

public static class PowercrewTests
{
    public static void Run()
    {
        string[] ask = File.ReadAllLines(Path.Combine(Application.dataPath, "../Library/Powercrew/ask"));
        string diary = ask[0];
        var mode = (TestMode)Enum.Parse(typeof(TestMode), ask[1]);
        var filter = new Filter { testMode = mode, groupNames = Lines(ask, "^"), categoryNames = Lines(ask, "!") };
        var api = ScriptableObject.CreateInstance<TestRunnerApi>();
        api.RetrieveTestList(mode, all =>
        {
            File.AppendAllText(diary, "{\"all\":" + all.TestCaseCount + "}\n");
            SessionState.SetString("PowercrewDiary", diary);
            api.Execute(new ExecutionSettings(filter));
        });
    }

    private static string[] Lines(string[] ask, string first)
    {
        string[] found = ask.Skip(2).Where(line => line.StartsWith(first, StringComparison.Ordinal)).ToArray();
        return found.Length == 0 ? null : found;
    }
}
