/* SPDX-License-Identifier: GPL-3.0-only */
#pragma once

#include <arpa/inet.h>
#include <atomic>
#include <netinet/in.h>
#include <string>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace bridge_test {

class HttpFixture {
  public:
    using Handler = void (*)(int socket, std::string const& path, std::string const& request);

    explicit HttpFixture(Handler handler) : m_handler(handler) {
        m_listener = ::socket(AF_INET, SOCK_STREAM, 0);
        if (m_listener < 0) {
            m_error = "could not create local HTTP fixture socket";
            return;
        }
        int reuse = 1;
        setsockopt(m_listener, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse));
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        address.sin_port = 0;
        if (::bind(m_listener, reinterpret_cast<sockaddr*>(&address), sizeof(address)) != 0 ||
            listen(m_listener, 16) != 0) {
            m_error = "could not start local HTTP fixture server";
            close(m_listener);
            m_listener = -1;
            return;
        }
        socklen_t length = sizeof(address);
        if (getsockname(m_listener, reinterpret_cast<sockaddr*>(&address), &length) != 0) {
            m_error = "could not inspect local HTTP fixture server";
            close(m_listener);
            m_listener = -1;
            return;
        }
        m_port = ntohs(address.sin_port);
        m_accept_thread = std::thread([this] { accept_connections(); });
        m_valid = true;
    }

    ~HttpFixture() {
        m_stopping = true;
        if (m_listener >= 0) {
            shutdown(m_listener, SHUT_RDWR);
            close(m_listener);
        }
        if (m_accept_thread.joinable())
            m_accept_thread.join();
        for (auto& worker : m_workers) {
            if (worker.joinable())
                worker.join();
        }
    }

    std::string url(std::string const& path, std::string const& host = "127.0.0.1") const {
        return "http://" + host + ":" + std::to_string(m_port) + path;
    }
    bool valid() const {
        return m_valid;
    }
    std::string const& error() const {
        return m_error;
    }

    static bool send_all(int socket, char const* data, size_t size) {
        while (size > 0) {
#ifdef MSG_NOSIGNAL
            auto written = send(socket, data, size, MSG_NOSIGNAL);
#else
            auto written = send(socket, data, size, 0);
#endif
            if (written <= 0)
                return false;
            data += written;
            size -= static_cast<size_t>(written);
        }
        return true;
    }

  private:
    void accept_connections() {
        while (!m_stopping) {
            auto client = accept(m_listener, nullptr, nullptr);
            if (client < 0) {
                if (m_stopping)
                    break;
                continue;
            }
#ifdef SO_NOSIGPIPE
            int no_sigpipe = 1;
            setsockopt(client, SOL_SOCKET, SO_NOSIGPIPE, &no_sigpipe, sizeof(no_sigpipe));
#endif
            m_workers.emplace_back([this, client] { respond(client); });
        }
    }

    void respond(int socket) {
        std::string request;
        char buffer[2048];
        while (request.find("\r\n\r\n") == std::string::npos && request.size() < 16384) {
            auto count = recv(socket, buffer, sizeof(buffer), 0);
            if (count <= 0)
                break;
            request.append(buffer, static_cast<size_t>(count));
        }
        auto first_space = request.find(' ');
        auto second_space = first_space == std::string::npos ? std::string::npos : request.find(' ', first_space + 1);
        auto path = first_space == std::string::npos || second_space == std::string::npos
                        ? std::string{}
                        : request.substr(first_space + 1, second_space - first_space - 1);

        m_handler(socket, path, request);
        close(socket);
    }

    Handler m_handler;
    int m_listener{-1};
    std::atomic<bool> m_stopping{};
    uint16_t m_port{};
    std::thread m_accept_thread;
    std::vector<std::thread> m_workers;
    std::string m_error;
    bool m_valid{};
};

} // namespace bridge_test
