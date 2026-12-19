// Checks the password manager's hooks in the engine: a login form that the user submits, and a login field that the
// user focuses or that loses the focus, are reported for the top-level document of an ordinary view only, and a chosen
// login is filled into the focused form of the origin it was saved for and nowhere else. Pages come from loopback HTTP
// servers on two ports, so the second one is a cross-origin frame.

#include <elaris_ladybird.h>

#include <arpa/inet.h>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <mutex>
#include <netinet/in.h>
#include <sstream>
#include <string>
#include <string_view>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

#include "dev_options.h"

namespace {

constexpr int32_t view_size = 400;

struct LoginSubmit {
    uint64_t view{};
    std::string origin;
    std::string username;
    std::string password;
    std::string current_password;
};

struct LoginField {
    uint64_t view{};
    int32_t kind{};
    std::string origin;
    int32_t rect[4]{};
};

struct Events {
    std::string titles[3];
    std::vector<LoginSubmit> submits;
    std::vector<LoginField> fields;
};

void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    auto text = [](char const* value) { return std::string(value ? value : ""); };
    if (event->kind == ELARIS_LADYBIRD_TITLE && event->view_id < 3)
        events.titles[event->view_id] = text(event->text);
    if (event->kind == ELARIS_LADYBIRD_LOGIN_SUBMITTED)
        events.submits.push_back({event->view_id, text(event->text), text(event->selection), text(event->destination),
                                  text(event->current_password)});
    if (event->kind == ELARIS_LADYBIRD_LOGIN_FIELD) {
        LoginField field{event->view_id, event->value, text(event->text), {}};
        std::memcpy(field.rect, event->caret, sizeof(field.rect));
        events.fields.push_back(field);
    }
}

bool check(int32_t result, char const* operation) {
    if (result == 0)
        return true;
    std::cerr << operation << " failed: " << elaris_ladybird_last_error() << '\n';
    return false;
}

// Serves login.html, with the origin of the other server in place of FRAME_ORIGIN, and answers a sign-in to /done.
class LoginServer {
  public:
    explicit LoginServer(std::string page) : m_page(std::move(page)) {
        m_listener = ::socket(AF_INET, SOCK_STREAM, 0);
        if (m_listener < 0)
            return;
        int reuse = 1;
        setsockopt(m_listener, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse));
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        socklen_t length = sizeof(address);
        if (::bind(m_listener, reinterpret_cast<sockaddr*>(&address), sizeof(address)) != 0 ||
            listen(m_listener, 16) != 0 ||
            getsockname(m_listener, reinterpret_cast<sockaddr*>(&address), &length) != 0) {
            close(m_listener);
            m_listener = -1;
            return;
        }
        m_origin = "http://127.0.0.1:" + std::to_string(ntohs(address.sin_port));
        m_accept_thread = std::thread([this] { accept_connections(); });
    }

    ~LoginServer() {
        m_stopping = true;
        if (m_listener >= 0) {
            shutdown(m_listener, SHUT_RDWR);
            close(m_listener);
        }
        if (m_accept_thread.joinable())
            m_accept_thread.join();
        std::lock_guard lock(m_workers_lock);
        for (auto& worker : m_workers) {
            if (worker.joinable())
                worker.join();
        }
    }

    bool valid() const {
        return m_listener >= 0;
    }
    std::string const& origin() const {
        return m_origin;
    }
    void set_frame_origin(std::string origin) {
        std::lock_guard lock(m_workers_lock);
        m_frame_origin = std::move(origin);
    }
    unsigned sign_ins() const {
        return m_sign_ins.load();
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
            std::lock_guard lock(m_workers_lock);
            m_workers.emplace_back([this, client] { respond(client); });
        }
    }

    static bool send_all(int socket, std::string_view data) {
        while (!data.empty()) {
#ifdef MSG_NOSIGNAL
            auto written = send(socket, data.data(), data.size(), MSG_NOSIGNAL);
#else
            auto written = send(socket, data.data(), data.size(), 0);
#endif
            if (written <= 0)
                return false;
            data.remove_prefix(static_cast<size_t>(written));
        }
        return true;
    }

    // The request head, and its body when it has a Content-Length, so the connection closes cleanly.
    static std::string read_request(int socket) {
        std::string request;
        char buffer[2048];
        size_t wanted = std::string::npos;
        while (request.size() < 65536) {
            auto head_end = request.find("\r\n\r\n");
            if (head_end != std::string::npos && wanted == std::string::npos) {
                wanted = head_end + 4;
                auto head = request.substr(0, head_end);
                for (auto& character : head)
                    character = static_cast<char>(std::tolower(static_cast<unsigned char>(character)));
                if (auto header = head.find("\r\ncontent-length:"); header != std::string::npos)
                    wanted += std::strtoul(head.c_str() + header + 17, nullptr, 10);
            }
            if (wanted != std::string::npos && request.size() >= wanted)
                break;
            auto count = recv(socket, buffer, sizeof(buffer), 0);
            if (count <= 0)
                break;
            request.append(buffer, static_cast<size_t>(count));
        }
        return request;
    }

    void respond(int socket) {
        auto request = read_request(socket);
        auto first_space = request.find(' ');
        auto second_space = first_space == std::string::npos ? std::string::npos : request.find(' ', first_space + 1);
        auto target = second_space == std::string::npos
                          ? std::string{}
                          : request.substr(first_space + 1, second_space - first_space - 1);
        auto path = target.substr(0, target.find('?'));
        std::string status = "200 OK";
        std::string body;
        if (path == "/login.html") {
            body = m_page;
            std::string frame_origin;
            {
                std::lock_guard lock(m_workers_lock);
                frame_origin = m_frame_origin;
            }
            for (auto at = body.find("FRAME_ORIGIN"); at != std::string::npos; at = body.find("FRAME_ORIGIN"))
                body.replace(at, 12, frame_origin);
        } else if (path == "/done" && request.starts_with("POST ")) {
            ++m_sign_ins;
            body = "<!doctype html><title>done</title>signed in";
        } else {
            status = "404 Not Found";
        }
        auto response = "HTTP/1.1 " + status +
                        "\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: "
                        "close\r\nContent-Length: " +
                        std::to_string(body.size()) + "\r\n\r\n" + body;
        (void)send_all(socket, response);
        shutdown(socket, SHUT_WR);
        close(socket);
    }

    std::string m_page;
    std::string m_origin;
    std::string m_frame_origin;
    int m_listener{-1};
    std::atomic<bool> m_stopping{};
    std::atomic<unsigned> m_sign_ins{};
    std::thread m_accept_thread;
    std::mutex m_workers_lock;
    std::vector<std::thread> m_workers;
};

class Harness {
  public:
    Harness(ElarisLadybird* bridge, Events& events) : m_bridge(bridge), m_events(events) {}

    bool pump_until(std::function<bool()> const& done, std::chrono::milliseconds timeout = std::chrono::seconds(15)) {
        auto deadline = std::chrono::steady_clock::now() + timeout;
        while (!done() && std::chrono::steady_clock::now() < deadline) {
            if (!check(elaris_ladybird_pump(m_bridge), "pump"))
                return false;
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
        return done();
    }

    bool pump_for(std::chrono::milliseconds duration) {
        auto end = std::chrono::steady_clock::now() + duration;
        while (std::chrono::steady_clock::now() < end) {
            if (!check(elaris_ladybird_pump(m_bridge), "pump"))
                return false;
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
        return true;
    }

    bool wait_for_title(uint64_t view, std::string const& title) {
        if (pump_until([&] { return m_events.titles[view] == title; }))
            return true;
        std::cerr << "view " << view << " never showed title \"" << title << "\", last \"" << m_events.titles[view]
                  << "\"\n";
        return false;
    }

    bool load(ElarisLadybirdView* view, uint64_t id, std::string const& url) {
        m_events.titles[id].clear();
        return check(elaris_ladybird_load(view, url.c_str()), "load") && wait_for_title(id, "login") &&
               pump_for(std::chrono::milliseconds(300));
    }

    static bool click(ElarisLadybirdView* view, int32_t x, int32_t y) {
        ElarisLadybirdMouseEvent press{};
        press.type = ELARIS_LADYBIRD_MOUSE_DOWN;
        press.x = x;
        press.y = y;
        press.button = ELARIS_LADYBIRD_BUTTON_PRIMARY;
        press.buttons = ELARIS_LADYBIRD_BUTTON_PRIMARY;
        press.click_count = 1;
        auto release = press;
        release.type = ELARIS_LADYBIRD_MOUSE_UP;
        release.buttons = 0;
        return check(elaris_ladybird_mouse_event(view, &press), "press") &&
               check(elaris_ladybird_mouse_event(view, &release), "release");
    }

    static bool key(ElarisLadybirdView* view, ElarisLadybirdKey key, uint32_t code_point = 0) {
        ElarisLadybirdKeyEvent event{};
        event.type = ELARIS_LADYBIRD_KEY_PRESS;
        event.key = key;
        event.code_point = code_point;
        if (!check(elaris_ladybird_key_event(view, &event), "key press"))
            return false;
        event.type = ELARIS_LADYBIRD_KEY_RELEASE;
        return check(elaris_ladybird_key_event(view, &event), "key release");
    }

    bool type(ElarisLadybirdView* view, std::string_view text) {
        for (auto character : text) {
            if (!key(view, ELARIS_LADYBIRD_KEY_CHARACTER, static_cast<unsigned char>(character)) ||
                !pump_for(std::chrono::milliseconds(10)))
                return false;
        }
        return pump_for(std::chrono::milliseconds(100));
    }

    // Clicks a field of the form and waits until the engine has focused it, which a login field reports.
    bool focus_field(ElarisLadybirdView* view, uint64_t id, int32_t x, int32_t y, int32_t kind) {
        auto before = m_events.fields.size();
        if (!click(view, x, y))
            return false;
        auto reported = [&] {
            for (auto index = before; index < m_events.fields.size(); ++index) {
                if (m_events.fields[index].view == id && m_events.fields[index].kind == kind)
                    return true;
            }
            return false;
        };
        if (pump_until(reported, std::chrono::seconds(5)))
            return pump_for(std::chrono::milliseconds(100));
        std::cerr << "focusing the field at " << x << ',' << y << " did not report a login field of kind " << kind
                  << '\n';
        return false;
    }

    // Clicks the field at x, y and types text into it.
    bool fill_in(ElarisLadybirdView* view, int32_t x, int32_t y, std::string_view text) {
        return click(view, x, y) && pump_for(std::chrono::milliseconds(100)) && type(view, text);
    }

    // Types a login into the form and presses Enter in its password field.
    bool sign_in(ElarisLadybirdView* view, std::string_view username, std::string_view password) {
        return fill_in(view, 30, 20, username) && fill_in(view, 30, 60, password) &&
               key(view, ELARIS_LADYBIRD_KEY_RETURN);
    }

  private:
    ElarisLadybird* m_bridge;
    Events& m_events;
};

bool expect(bool condition, char const* message) {
    if (!condition)
        std::cerr << message << '\n';
    return condition;
}

bool submit_reports_login(Harness& harness, Events& events, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html"))
        return false;
    events.submits.clear();
    if (!harness.sign_in(tab, "ann", "hunter2") || !harness.wait_for_title(1, "done") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    if (!expect(events.submits.size() == 1, "a sign-in was not reported exactly once"))
        return false;
    auto const& submit = events.submits.front();
    if (submit.view != 1 || submit.origin != server.origin() || submit.username != "ann" ||
        submit.password != "hunter2") {
        std::cerr << "the sign-in was reported as view " << submit.view << ", origin \"" << submit.origin
                  << "\", username \"" << submit.username << "\" and a password of " << submit.password.size()
                  << " bytes\n";
        return false;
    }
    return true;
}

bool focus_reports_rect_and_blur_reports_gone(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                              LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html"))
        return false;
    events.fields.clear();
    if (!harness.focus_field(tab, 1, 30, 60, 2))
        return false;
    LoginField field;
    for (auto const& reported : events.fields) {
        if (reported.kind == 2)
            field = reported;
    }
    auto [x, y, width, height] = field.rect;
    if (field.origin != server.origin() || width <= 0 || height <= 0 || x < 0 || y < 0 || x + width > view_size ||
        y + height > view_size || x > 30 || y > 60 || x + width <= 30 || y + height <= 60) {
        std::cerr << "the password field was reported for \"" << field.origin << "\" at " << x << ',' << y << ' '
                  << width << 'x' << height << '\n';
        return false;
    }
    events.fields.clear();
    if (!Harness::click(tab, 350, 150))
        return false;
    auto gone = [&] {
        return !events.fields.empty() && events.fields.back().view == 1 && events.fields.back().kind == 0;
    };
    return expect(harness.pump_until(gone, std::chrono::seconds(5)), "leaving the password field did not report it");
}

bool fill_fills_focused_form(Harness& harness, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html") || !harness.focus_field(tab, 1, 30, 20, 1))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0), "fill login"))
        return false;
    return harness.wait_for_title(1, "fields:bob/s3cret");
}

// With no field focused, as when the login is chosen from the key button, the first login form takes it, and the focus
// stays where it was.
bool fill_fills_first_login_form(Harness& harness, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html"))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0), "fill login"))
        return false;
    if (!harness.wait_for_title(1, "fields:bob/s3cret"))
        return false;
    // The page names the element a key goes to.
    return Harness::key(tab, ELARIS_LADYBIRD_KEY_CHARACTER, 'z') && harness.wait_for_title(1, "focus:body");
}

// A login chosen from the key button skips copies of the login form the user can't see or edit, and a sign-up form.
bool fill_skips_forms_the_user_cannot_use(Harness& harness, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?decoys"))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0), "fill login"))
        return false;
    return harness.wait_for_title(1, "fields:bob/s3cret");
}

// A password field the user can't see before the form's own takes no login, and an empty field hidden from people
// between the username and password fields doesn't hide the username from a sign-in.
bool decoy_fields_take_no_login(Harness& harness, Events& events, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?decoy-first") || !harness.focus_field(tab, 1, 30, 20, 1))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 1), "fill login") ||
        !harness.wait_for_title(1, "fields:bob/s3cret"))
        return false;
    if (!harness.load(tab, 1, server.origin() + "/login.html?decoy-first"))
        return false;
    events.submits.clear();
    if (!harness.fill_in(tab, 30, 20, "ann") || !harness.fill_in(tab, 30, 60, "pw") ||
        !Harness::key(tab, ELARIS_LADYBIRD_KEY_RETURN) || !harness.wait_for_title(1, "done") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    return expect(events.submits.size() == 1 && events.submits.front().username == "ann" &&
                      events.submits.front().password == "pw",
                  "a sign-in past hidden fields lost its username");
}

// Login fields in the shadow trees of components inside a form are a login form: a focus on one is reported, a fill
// reaches them with a field focused or with none, and a sign-in is reported.
bool shadow_fields_are_a_login_form(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                    LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?shadow") || !harness.focus_field(tab, 1, 30, 20, 1))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 1), "fill login") ||
        !harness.wait_for_title(1, "fields:bob/s3cret"))
        return false;
    if (!harness.load(tab, 1, server.origin() + "/login.html?shadow"))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "amy", "hunter2", 0), "fill login") ||
        !harness.wait_for_title(1, "fields:amy/hunter2"))
        return false;
    if (!harness.load(tab, 1, server.origin() + "/login.html?shadow"))
        return false;
    events.submits.clear();
    // Return in a field of no form submits nothing, so the user presses the form's button.
    if (!harness.fill_in(tab, 30, 20, "ann") || !harness.fill_in(tab, 30, 60, "pw") || !Harness::click(tab, 20, 95) ||
        !harness.wait_for_title(1, "done") || !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    return expect(events.submits.size() == 1 && events.submits.front().username == "ann" &&
                      events.submits.front().password == "pw",
                  "a sign-in in shadow trees was not reported");
}

bool fill_refuses_other_origin(Harness& harness, Events& events, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html") || !harness.focus_field(tab, 1, 30, 20, 1))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, "http://127.0.0.1:1", "eve", "stolen", 0), "fill another origin"))
        return false;
    if (!harness.pump_for(std::chrono::seconds(1)) ||
        !expect(events.titles[1] == "login", "a login of another origin was filled"))
        return false;
    // Signing in with only a password typed shows that neither field holds the other origin's login.
    events.submits.clear();
    if (!Harness::click(tab, 30, 60) || !harness.pump_for(std::chrono::milliseconds(100)) || !harness.type(tab, "pw") ||
        !Harness::key(tab, ELARIS_LADYBIRD_KEY_RETURN) || !harness.wait_for_title(1, "done") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    return expect(events.submits.size() == 1 && events.submits.front().username.empty() &&
                      events.submits.front().password == "pw",
                  "the form held a login of another origin");
}

// A form with a current and a new password reports the new one, the field the page marks as a new password or else the
// one typed twice, and the current one too. A sign-in form with a second password field that is neither, such as a
// token, reports the first as the password and no current one.
bool change_password_form_reports_new_password(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                               LoginServer const& server) {
    struct Form {
        char const* query;
        // Typed into the password fields at y = 60, 140 and 180; null leaves the field out.
        char const* passwords[3];
        char const* expected;
        char const* current;
    };
    Form const forms[] = {
        {"?change", {"old", "new1", "other"}, "new1", "old"},
        {"?change-plain", {"old", "new2", "new2"}, "new2", "old"},
        {"?token", {"secret", "123456", nullptr}, "secret", ""},
    };
    int const tops[] = {60, 140, 180};
    for (auto const& form : forms) {
        if (!harness.load(tab, 1, server.origin() + "/login.html" + form.query))
            return false;
        events.submits.clear();
        if (!harness.fill_in(tab, 30, 20, "ann"))
            return false;
        for (size_t index = 0; index < 3; ++index) {
            if (form.passwords[index] && !harness.fill_in(tab, 30, tops[index], form.passwords[index]))
                return false;
        }
        if (!Harness::key(tab, ELARIS_LADYBIRD_KEY_RETURN) || !harness.wait_for_title(1, "done") ||
            !harness.pump_for(std::chrono::milliseconds(300)))
            return false;
        if (events.submits.size() != 1 || events.submits.front().username != "ann" ||
            events.submits.front().password != form.expected ||
            events.submits.front().current_password != form.current) {
            std::cerr << "the form at " << form.query << " reported " << events.submits.size()
                      << " sign-ins, the first with a password of "
                      << (events.submits.empty() ? 0 : events.submits.front().password.size()) << " bytes\n";
            return false;
        }
    }
    return true;
}

bool frame_login_is_not_reported(Harness& harness, Events& events, ElarisLadybirdView* tab, LoginServer const& server,
                                 LoginServer const& frame_server) {
    events.submits.clear();
    auto before = frame_server.sign_ins();
    if (!harness.load(tab, 1, server.origin() + "/login.html?frame") ||
        !harness.pump_for(std::chrono::milliseconds(500)))
        return false;
    // The frame's fields sit 10 pixels right of and 200 below the page's.
    if (!harness.fill_in(tab, 30, 220, "x") || !harness.fill_in(tab, 30, 260, "y") ||
        !Harness::key(tab, ELARIS_LADYBIRD_KEY_RETURN))
        return false;
    if (!expect(harness.pump_until([&] { return frame_server.sign_ins() > before; }), "the frame did not sign in") ||
        !harness.pump_for(std::chrono::milliseconds(500)))
        return false;
    return expect(events.submits.empty(), "a sign-in inside a frame was reported");
}

// A page that submits a login by itself, with no user around, is not reported, though it signs in.
bool scripted_submit_is_not_reported(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                     LoginServer const& server) {
    events.submits.clear();
    auto before = server.sign_ins();
    if (!check(elaris_ladybird_load(tab, (server.origin() + "/login.html?script").c_str()), "load") ||
        !expect(harness.pump_until([&] { return server.sign_ins() > before; }), "the page did not sign in by itself") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    return expect(events.submits.empty(), "a sign-in a script made on load was reported");
}

// A field that the page focuses by itself is not reported until the user presses it.
bool scripted_focus_waits_for_a_press(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                      LoginServer const& server) {
    events.fields.clear();
    if (!harness.load(tab, 1, server.origin() + "/login.html?autofocus") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    for (auto const& field : events.fields) {
        if (field.kind != 0)
            return expect(false, "a field the page focused by itself was reported");
    }
    return harness.focus_field(tab, 1, 30, 20, 1);
}

// A password field that the page turned into a text field to show the password is still one.
bool revealed_password_field_is_a_login_field(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                              LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?reveal") || !harness.focus_field(tab, 1, 30, 60, 2))
        return false;
    events.submits.clear();
    if (!harness.sign_in(tab, "ann", "shown") || !harness.wait_for_title(1, "done") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    return expect(events.submits.size() == 1 && events.submits.front().username == "ann" &&
                      events.submits.front().password == "shown",
                  "a sign-in with the password shown was not reported with its password");
}

// Fields outside any form are a login form of their own, which a fill reaches.
bool formless_fields_are_filled(Harness& harness, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?formless") || !harness.focus_field(tab, 1, 30, 20, 1))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 1), "fill login"))
        return false;
    return harness.wait_for_title(1, "fields:bob/s3cret");
}

// A field the user cannot edit is left alone; the password still goes in.
bool readonly_username_is_left_alone(Harness& harness, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?readonly"))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0), "fill login"))
        return false;
    return harness.wait_for_title(1, "fields:/s3cret");
}

// A card's security code in a password field is no login.
bool security_code_is_no_login(Harness& harness, Events& events, ElarisLadybirdView* tab, LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?cvc"))
        return false;
    events.fields.clear();
    events.submits.clear();
    if (!harness.sign_in(tab, "4111", "123") || !harness.wait_for_title(1, "done") ||
        !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    for (auto const& field : events.fields) {
        if (field.kind != 0)
            return expect(false, "a security code field was reported as a login field");
    }
    return expect(events.submits.empty(), "a form with a security code was reported as a sign-in");
}

// A password the browser could not pass on whole is not reported: one too long, and one with a NUL.
bool unreportable_passwords_are_not_reported(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                             LoginServer const& server) {
    for (auto query : {"?long", "?nul"}) {
        if (!harness.load(tab, 1, server.origin() + "/login.html" + query))
            return false;
        events.submits.clear();
        if (!harness.fill_in(tab, 30, 20, "ann") || !Harness::key(tab, ELARIS_LADYBIRD_KEY_RETURN) ||
            !harness.wait_for_title(1, "done") || !harness.pump_for(std::chrono::milliseconds(300)))
            return false;
        if (!events.submits.empty()) {
            std::cerr << "the password of " << query << " was reported\n";
            return false;
        }
    }
    return true;
}

// A login chosen under its field goes nowhere once no login field has the focus.
bool focused_only_fill_needs_a_focused_field(Harness& harness, Events& events, ElarisLadybirdView* tab,
                                             LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html"))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 1), "fill login") ||
        !harness.pump_for(std::chrono::seconds(1)))
        return false;
    return expect(events.titles[1] == "login", "a login chosen under a field was filled with no field focused");
}

// With the focus in a frame, a login chosen from the key button goes into the page's first login form.
bool fill_reaches_the_page_while_a_frame_has_focus(Harness& harness, ElarisLadybirdView* tab,
                                                   LoginServer const& server) {
    if (!harness.load(tab, 1, server.origin() + "/login.html?frame") ||
        !harness.pump_for(std::chrono::milliseconds(500)))
        return false;
    if (!Harness::click(tab, 30, 220) || !harness.pump_for(std::chrono::milliseconds(300)))
        return false;
    if (!check(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0), "fill login"))
        return false;
    return harness.wait_for_title(1, "fields:bob/s3cret");
}

bool private_view_reports_nothing(Harness& harness, Events& events, ElarisLadybird* bridge, LoginServer const& server) {
    ElarisLadybirdView* tab{};
    if (!check(elaris_ladybird_create_private_view(bridge, 2, &tab), "create private view"))
        return false;
    auto passed = check(elaris_ladybird_resize(tab, view_size, view_size, 1.0), "resize private view") &&
                  check(elaris_ladybird_set_focus(tab, 1), "focus private view") &&
                  harness.load(tab, 2, server.origin() + "/login.html");
    events.submits.clear();
    events.fields.clear();
    passed = passed && harness.sign_in(tab, "ann", "hunter2") && harness.wait_for_title(2, "done") &&
             harness.pump_for(std::chrono::milliseconds(300));
    passed = passed && expect(events.submits.empty(), "a private view reported a sign-in") &&
             expect(events.fields.empty(), "a private view reported a login field");
    passed = passed && expect(elaris_ladybird_fill_login(tab, server.origin().c_str(), "bob", "s3cret", 0) != 0,
                              "a private view accepted a login to fill");
    elaris_ladybird_destroy_view(tab);
    return passed;
}

bool fill_rejects_missing_arguments(ElarisLadybirdView* tab, std::string const& origin) {
    return expect(elaris_ladybird_fill_login(nullptr, origin.c_str(), "bob", "s3cret", 0) != 0 &&
                      elaris_ladybird_fill_login(tab, nullptr, "bob", "s3cret", 0) != 0 &&
                      elaris_ladybird_fill_login(tab, origin.c_str(), nullptr, "s3cret", 0) != 0 &&
                      elaris_ladybird_fill_login(tab, origin.c_str(), "bob", nullptr, 0) != 0,
                  "a fill without a view, origin, username or password was accepted");
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    if (argc != 4) {
        std::cerr << "usage: elaris_ladybird_password_forms RESOURCE_DIR PROFILE_DIR LOGIN_PAGE\n";
        return 2;
    }
    std::ifstream page_file(argv[3]);
    std::stringstream page;
    page << page_file.rdbuf();
    if (!page_file || page.str().empty()) {
        std::cerr << "could not read " << argv[3] << '\n';
        return 1;
    }
    LoginServer server(page.str());
    LoginServer frame_server(page.str());
    if (!server.valid() || !frame_server.valid()) {
        std::cerr << "could not start the loopback HTTP servers\n";
        return 1;
    }
    server.set_frame_origin(frame_server.origin());
    frame_server.set_frame_origin(server.origin());

    auto profile_dir = std::filesystem::absolute(argv[2]).string();
    std::filesystem::remove_all(profile_dir);
    Events events;
    ElarisLadybird* bridge{};
    if (!check(elaris_ladybird_create(argv[1], profile_dir.c_str(), on_event, &events, &bridge), "initialize"))
        return 1;
    ElarisLadybirdView* tab{};
    bool passed = check(elaris_ladybird_create_view(bridge, 1, &tab), "create view") &&
                  check(elaris_ladybird_resize(tab, view_size, view_size, 1.0), "resize view") &&
                  check(elaris_ladybird_set_focus(tab, 1), "focus view");
    Harness harness(bridge, events);
    struct Case {
        char const* name;
        std::function<bool()> run;
    };
    Case const cases[] = {
        {"submit_reports_login", [&] { return submit_reports_login(harness, events, tab, server); }},
        {"focus_reports_rect_and_blur_reports_gone",
         [&] { return focus_reports_rect_and_blur_reports_gone(harness, events, tab, server); }},
        {"fill_fills_focused_form", [&] { return fill_fills_focused_form(harness, tab, server); }},
        {"fill_fills_first_login_form", [&] { return fill_fills_first_login_form(harness, tab, server); }},
        {"fill_skips_forms_the_user_cannot_use",
         [&] { return fill_skips_forms_the_user_cannot_use(harness, tab, server); }},
        {"decoy_fields_take_no_login", [&] { return decoy_fields_take_no_login(harness, events, tab, server); }},
        {"shadow_fields_are_a_login_form",
         [&] { return shadow_fields_are_a_login_form(harness, events, tab, server); }},
        {"fill_refuses_other_origin", [&] { return fill_refuses_other_origin(harness, events, tab, server); }},
        {"change_password_form_reports_new_password",
         [&] { return change_password_form_reports_new_password(harness, events, tab, server); }},
        {"frame_login_is_not_reported",
         [&] { return frame_login_is_not_reported(harness, events, tab, server, frame_server); }},
        {"scripted_submit_is_not_reported",
         [&] { return scripted_submit_is_not_reported(harness, events, tab, server); }},
        {"scripted_focus_waits_for_a_press",
         [&] { return scripted_focus_waits_for_a_press(harness, events, tab, server); }},
        {"revealed_password_field_is_a_login_field",
         [&] { return revealed_password_field_is_a_login_field(harness, events, tab, server); }},
        {"formless_fields_are_filled", [&] { return formless_fields_are_filled(harness, tab, server); }},
        {"readonly_username_is_left_alone", [&] { return readonly_username_is_left_alone(harness, tab, server); }},
        {"security_code_is_no_login", [&] { return security_code_is_no_login(harness, events, tab, server); }},
        {"unreportable_passwords_are_not_reported",
         [&] { return unreportable_passwords_are_not_reported(harness, events, tab, server); }},
        {"focused_only_fill_needs_a_focused_field",
         [&] { return focused_only_fill_needs_a_focused_field(harness, events, tab, server); }},
        {"fill_reaches_the_page_while_a_frame_has_focus",
         [&] { return fill_reaches_the_page_while_a_frame_has_focus(harness, tab, server); }},
        {"fill_rejects_missing_arguments", [&] { return fill_rejects_missing_arguments(tab, server.origin()); }},
        {"private_view_reports_nothing", [&] { return private_view_reports_nothing(harness, events, bridge, server); }},
    };
    for (auto const& test : cases) {
        if (!passed)
            break;
        passed = test.run();
        std::cerr << (passed ? "PASS " : "FAIL ") << test.name << '\n';
    }
    if (tab)
        elaris_ladybird_destroy_view(tab);
    elaris_ladybird_destroy(bridge);
    std::filesystem::remove_all(profile_dir);
    return passed ? 0 : 1;
}
