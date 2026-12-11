using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;

namespace AutoBrightnessUI;

public partial class App : Application
{
    private static Mutex? _singleInstanceMutex;

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr FindWindow(string? lpClassName, string lpWindowName);

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    private void Application_Startup(object sender, StartupEventArgs e)
    {
        _singleInstanceMutex = new Mutex(true, "Local\\AutoBrightnessUI_SingleInstance", out bool createdNew);
        if (!createdNew)
        {
            IntPtr hwnd = FindWindow(null, "Auto-Brightness");
            if (hwnd != IntPtr.Zero)
            {
                ShowWindow(hwnd, 9); // SW_RESTORE
                SetForegroundWindow(hwnd);
            }
            Shutdown();
            return;
        }

        int port = 18123;
        for (int i = 0; i < e.Args.Length - 1; i++)
        {
            if (e.Args[i] == "--port" && int.TryParse(e.Args[i + 1], out int parsed))
            {
                port = parsed;
            }
        }
        var win = new MainWindow(port);
        win.Show();
    }
}
