// Written by `powercrew unity`. Each test is written down as soon as it is over, so that little is lost when Unity dies.
// It is part of the project because Play Mode can load all code again, and what was only sent to the Editor is gone then.
using System;
using System.IO;
using UnityEditor;
using UnityEditor.TestTools.TestRunner.Api;
using UnityEngine;

[InitializeOnLoad]
public sealed class PowercrewDiary : ICallbacks
{
    static PowercrewDiary() => ScriptableObject.CreateInstance<TestRunnerApi>().RegisterCallbacks(new PowercrewDiary());

    public void RunStarted(ITestAdaptor tests)
    {
    }

    public void TestStarted(ITestAdaptor test)
    {
        if (!test.IsSuite)
        {
            Write(new Line { began = test.FullName });
        }
    }

    public void TestFinished(ITestResultAdaptor result)
    {
        // What goes wrong before the first test of a class is only said by the class itself.
        bool counts = !result.Test.IsSuite || (result.TestStatus == TestStatus.Failed && !string.IsNullOrEmpty(result.StackTrace));
        if (counts)
        {
            string says = (result.Message + "\n" + result.StackTrace).Trim();
            Write(new Line { ended = result.Test.FullName, suite = result.Test.IsSuite, how = result.TestStatus.ToString(), says = says });
        }
    }

    public void RunFinished(ITestResultAdaptor result)
    {
        Write(new Line { over = true });
        SessionState.EraseString("PowercrewDiary");
    }

    private static void Write(Line line)
    {
        // Empty when somebody else runs tests.
        string diary = SessionState.GetString("PowercrewDiary", "");
        if (diary != "")
        {
            File.AppendAllText(diary, JsonUtility.ToJson(line) + "\n");
        }
    }

    [Serializable]
    private sealed class Line
    {
        public string began;
        public string ended;
        public string how;
        public string says;
        public bool suite;
        public bool over;
    }
}
