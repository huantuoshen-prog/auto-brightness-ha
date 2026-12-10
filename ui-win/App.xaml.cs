using System.Windows;

namespace AutoBrightnessUI;

public partial class App : Application
{
    private void Application_Startup(object sender, StartupEventArgs e)
    {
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
