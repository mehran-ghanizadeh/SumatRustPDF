using System;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;

namespace SumatRustPDF.Vsix.Ipc
{
    internal sealed class IpcConnection : IDisposable
    {
        private readonly Stream _stream;
        private readonly StreamWriter _writer;
        private readonly object _writeLock = new object();
        private volatile bool _closed;
        private int _closing;

        public event Action<string, JsonElement> MessageReceived;
        public event Action Closed;

        public IpcConnection(Stream connectedStream)
        {
            _stream = connectedStream;
            _writer = new StreamWriter(_stream, new UTF8Encoding(false)) { AutoFlush = false };
            _ = Task.Run(ReadLoopAsync);
        }

        public void Send(string type, object payload = null)
        {
            if (_closed) return;
            try
            {
                using (var buffer = new MemoryStream())
                {
                    using (var w = new Utf8JsonWriter(buffer))
                    {
                        w.WriteStartObject();
                        w.WriteString("type", type);
                        if (payload != null)
                        {
                            var el = JsonSerializer.SerializeToElement(payload);
                            foreach (var p in el.EnumerateObject()) p.WriteTo(w);
                        }
                        w.WriteEndObject();
                    }
                    var line = Encoding.UTF8.GetString(buffer.ToArray());
                    lock (_writeLock)
                    {
                        _writer.Write(line);
                        _writer.Write('\n');
                        _writer.Flush();
                    }
                }
            }
            catch
            {
                Close();
            }
        }

        private async Task ReadLoopAsync()
        {
            try
            {
                using var reader = new StreamReader(_stream, new UTF8Encoding(false));
                string line;
                while (!_closed && (line = await reader.ReadLineAsync()) != null)
                {
                    if (line.Length == 0) continue;
                    JsonDocument doc;
                    try { doc = JsonDocument.Parse(line); } catch { continue; }
                    using (doc)
                    {
                        if (doc.RootElement.TryGetProperty("type", out var t))
                        {
                            var type = t.GetString();
                            if (type != null)
                                MessageReceived?.Invoke(type, doc.RootElement.Clone());
                        }
                    }
                }
            }
            catch { /* pipe broken */ }
            finally { Close(); }
        }

        public void Close()
        {
            if (System.Threading.Interlocked.Exchange(ref _closing, 1) != 0) return;
            _closed = true;
            try { _stream.Dispose(); } catch { }
            Closed?.Invoke();
        }

        public void Dispose() => Close();
    }
}
