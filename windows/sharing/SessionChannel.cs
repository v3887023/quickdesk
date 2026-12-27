using System;
using System.IO;
using System.IO.Pipes;
using System.Net;
using System.Net.Sockets;
using System.Security.Principal;
using System.Text;
using System.Threading.Tasks;

// Lives in the RDP user's session. The pipe belongs to the boot agent and
// carries a single invitation followed by the Windows sharing stream.
sealed class SessionChannel : IDisposable {
    readonly NamedPipeClientStream pipe;
    readonly TcpClient desktop = new TcpClient(AddressFamily.InterNetwork);
    readonly TaskCompletionSource<NetworkStream> ready = new TaskCompletionSource<NetworkStream>();

    public SessionChannel(string name) {
        pipe = new NamedPipeClientStream(".", name, PipeDirection.InOut, PipeOptions.Asynchronous,
            TokenImpersonationLevel.Identification);
        pipe.Connect(5000);
        var utf8 = new UTF8Encoding(false);
        Console.SetIn(new StreamReader(pipe, utf8));
        Console.SetOut(new StreamWriter(pipe, utf8) { AutoFlush = true });
    }

    public void WatchAgent() {
        // The agent cannot send any RDP bytes until we return the invitation.
        // Reading now also dismisses a pending prompt if the requester cancels.
        Task.Run(async delegate {
            try {
                var first = new byte[1];
                if (await pipe.ReadAsync(first, 0, 1) == 1) {
                    var stream = await ready.Task;
                    await stream.WriteAsync(first, 0, 1);
                    await pipe.CopyToAsync(stream);
                }
            } finally { Environment.Exit(0); }
        });
    }

    public void Open(IPAddress localAddress, int port, string ticket) {
        desktop.Client.Bind(new IPEndPoint(localAddress, 0));
        desktop.Connect(localAddress, port);
        desktop.NoDelay = true;
        var stream = desktop.GetStream();
        Console.WriteLine("READY " + ticket);
        ready.SetResult(stream);
        Task.Run(async delegate {
            try { await stream.CopyToAsync(pipe); }
            finally { Environment.Exit(0); }
        });
    }

    public void Dispose() {
        desktop.Dispose();
        pipe.Dispose();
    }
}
