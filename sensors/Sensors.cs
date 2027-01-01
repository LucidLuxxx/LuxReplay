// Measures for the overlay, with two other projects' work: LibreHardwareMonitor's library (graphics card, processor,
// memory) and PresentMon (the frames of games).
//
// A program of its own because both need admin rights for some of it, which the rest of LuxReplay does without, and
// because the library is made for .NET. This needs only the .NET Framework that is part of Windows, and is compiled by
// build.rs with the compiler that comes with it (C# 5). The library is loaded when it runs, not when this is compiled.
//
// Usage: LuxReplaySensors <pipe>. Writes lines to the pipe, with tabs between the parts:
//   F  process  swap chain  milliseconds since its last frame      a frame of some program
//   V  hardware  name  kind  sensor  value                         a sensor
//   O  bytes  percent                                              memory and processor time of LuxReplay itself
//   .                                                              the end of a round of V and O, one every second
//   E  text                                                        why there are no frames
//   W  text                                                        why there are no sensors
// It ends when nobody reads the pipe any more.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Pipes;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

[assembly: AssemblyTitle("LuxReplay Sensors")]
[assembly: AssemblyProduct("LuxReplay")]

static class Sensors
{
    const string Session = "LuxReplay";
    static readonly string Folder = AppDomain.CurrentDomain.BaseDirectory;
    static readonly object Lock = new object();
    static StreamWriter pipe;
    static Process presentMon;

    static void Main(string[] args)
    {
        if (args.Length != 1) return;
        var client = new NamedPipeClientStream(".", args[0], PipeDirection.Out);
        try { client.Connect(5000); } catch (Exception) { return; }
        pipe = new StreamWriter(client, new UTF8Encoding(false), 16384);
        AppDomain.CurrentDomain.AssemblyResolve += (s, e) =>
        {
            var file = Path.Combine(Folder, new AssemblyName(e.Name).Name + ".dll");
            return File.Exists(file) ? Assembly.LoadFrom(file) : null;
        };
        try
        {
            new Thread(Frames) { IsBackground = true }.Start();
            Hardware();
        }
        catch (IOException) { } // the overlay is gone
        finally
        {
            try { if (presentMon != null && !presentMon.HasExited) presentMon.Kill(); } catch (Exception) { }
            // Windows would go on with the trace otherwise.
            try { Start("--session_name " + Session + " --terminate_existing_session").WaitForExit(3000); } catch (Exception) { }
        }
    }

    static void Write(string line)
    {
        lock (Lock) pipe.WriteLine(line);
    }

    static string Text(object value)
    {
        return Convert.ToString(value, CultureInfo.InvariantCulture).Replace('\t', ' ');
    }

    // ---- frames ----------------------------------------------------------------------------------------

    static Process Start(string arguments)
    {
        return Process.Start(new ProcessStartInfo(Path.Combine(Folder, "PresentMon.exe"), arguments)
        {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true,
        });
    }

    static void Frames()
    {
        try
        {
            // Only the calls that present a frame are counted. Otherwise PresentMon follows each frame to the monitor and
            // leaves out those it loses on the way, which is most of them in some games that run borderless.
            presentMon = Start("--output_stdout --no_console_stats --v1_metrics --no_track_display --no_track_gpu --no_track_input --exclude dwm.exe --stop_existing_session --session_name " + Session);
            var problems = new StringBuilder();
            presentMon.ErrorDataReceived += (s, e) => { if (e.Data != null) lock (problems) problems.Append(e.Data.Trim()).Append(' '); };
            presentMon.BeginErrorReadLine();
            int process = -1, chain = -1, time = -1;
            string line;
            while ((line = presentMon.StandardOutput.ReadLine()) != null)
            {
                // (In case it writes 16 bits per letter.)
                var parts = line.Replace("\0", "").Trim('\uFEFF', ' ').Split(',');
                if (time < 0)
                {
                    process = Array.IndexOf(parts, "ProcessID");
                    chain = Array.IndexOf(parts, "SwapChainAddress");
                    time = Array.FindIndex(parts, p => p.Equals("MsBetweenPresents", StringComparison.OrdinalIgnoreCase));
                    if (process < 0 || chain < 0) time = -1;
                }
                else if (parts.Length > Math.Max(time, Math.Max(process, chain)))
                {
                    Write("F\t" + parts[process] + "\t" + parts[chain] + "\t" + parts[time]);
                }
            }
            presentMon.WaitForExit();
            lock (problems) Write("E\t" + (problems.ToString().Contains("access denied") ? "access denied" : Text(problems)));
        }
        catch (IOException) { }
        catch (ObjectDisposedException) { }
        catch (Exception e)
        {
            try { Write("E\t" + Text(e.Message)); } catch (Exception) { }
        }
    }

    // ---- sensors ---------------------------------------------------------------------------------------

    static void Hardware()
    {
        Action round = () => { };
        try { round = Library(); }
        catch (Exception e) { Write("W\t" + Text((e.InnerException ?? e).Message)); }
        var next = Stopwatch.StartNew();
        while (true)
        {
            try { round(); }
            catch (IOException) { throw; }
            catch (Exception e)
            {
                Write("W\t" + Text((e.InnerException ?? e).Message));
                round = () => { };
            }
            Own();
            lock (Lock) { pipe.WriteLine("."); pipe.Flush(); }
            // Frames are passed on more often than that.
            for (int i = 0; i < 4; i++)
            {
                Thread.Sleep((int)Math.Max(0, 250 * (i + 1) - next.ElapsedMilliseconds));
                lock (Lock) pipe.Flush();
            }
            next.Restart();
        }
    }

    /// Opens LibreHardwareMonitor's library and returns what reads and writes all sensors.
    static Action Library()
    {
        var library = Assembly.LoadFrom(Path.Combine(Folder, "LibreHardwareMonitorLib.dll"));
        var type = library.GetType("LibreHardwareMonitor.Hardware.Computer", true);
        var hardware = library.GetType("LibreHardwareMonitor.Hardware.IHardware", true);
        var sensor = library.GetType("LibreHardwareMonitor.Hardware.ISensor", true);
        var computer = Activator.CreateInstance(type);
        foreach (var part in new[] { "IsGpuEnabled", "IsCpuEnabled", "IsMemoryEnabled" }) type.GetProperty(part).SetValue(computer, true, null);
        type.GetMethod("Open", Type.EmptyTypes).Invoke(computer, null);
        var update = hardware.GetMethod("Update");
        PropertyInfo list = type.GetProperty("Hardware"), kind = hardware.GetProperty("HardwareType"), name = hardware.GetProperty("Name"), sensors = hardware.GetProperty("Sensors");
        PropertyInfo what = sensor.GetProperty("SensorType"), sensorName = sensor.GetProperty("Name"), value = sensor.GetProperty("Value");
        var wanted = new HashSet<string> { "Load", "Temperature", "Power", "Data", "SmallData" };
        return () =>
        {
            foreach (var h in (IEnumerable)list.GetValue(computer, null))
            {
                update.Invoke(h, null);
                foreach (var s in (IEnumerable)sensors.GetValue(h, null))
                {
                    var v = value.GetValue(s, null);
                    var t = Text(what.GetValue(s, null));
                    var n = Text(sensorName.GetValue(s, null));
                    if (v != null && wanted.Contains(t) && !n.Contains("#")) // (# are single cores)
                        Write("V\t" + Text(kind.GetValue(h, null)) + "\t" + Text(name.GetValue(h, null)) + "\t" + t + "\t" + n + "\t" + Text(v));
                }
            }
        };
    }

    // ---- LuxReplay itself ------------------------------------------------------------------------------

    [StructLayout(LayoutKind.Sequential)]
    struct Memory
    {
        public uint Size, PageFaults;
        public UIntPtr PeakWorkingSet, WorkingSet, PeakPaged, Paged, PeakNonPaged, NonPaged, Pagefile, PeakPagefile, Private, PrivateWorkingSet;
        public ulong SharedCommit;
    }

    [DllImport("psapi.dll")]
    static extern bool GetProcessMemoryInfo(IntPtr process, ref Memory memory, uint size);

    static Dictionary<int, double> lastTimes = new Dictionary<int, double>();
    static readonly Stopwatch since = Stopwatch.StartNew();

    /// All of its processes, this one and PresentMon included. Memory as the Task Manager counts it.
    static void Own()
    {
        double bytes = 0, used = 0, seconds = since.Elapsed.TotalSeconds;
        since.Restart();
        var times = new Dictionary<int, double>();
        var all = new List<Process>(Process.GetProcessesByName("LuxReplay")) { Process.GetCurrentProcess() };
        if (presentMon != null) all.Add(presentMon);
        foreach (var p in all)
        {
            try
            {
                var m = new Memory { Size = (uint)Marshal.SizeOf(typeof(Memory)) };
                // (Windows before 10 22H2 doesn't know the private part.)
                bytes += GetProcessMemoryInfo(p.Handle, ref m, m.Size) ? m.PrivateWorkingSet.ToUInt64() : (ulong)p.WorkingSet64;
                var t = p.TotalProcessorTime.TotalSeconds;
                double before;
                times[p.Id] = t;
                if (lastTimes.TryGetValue(p.Id, out before)) used += t - before;
            }
            catch (Exception) { } // it has just ended
            if (p != presentMon) p.Dispose();
        }
        lastTimes = times;
        Write("O\t" + Text(bytes) + "\t" + Text(used / Math.Max(seconds, 0.1) / Environment.ProcessorCount * 100));
    }
}
