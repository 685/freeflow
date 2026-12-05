// Freeflow local App AI client.
import 'dart:convert';

import 'package:http/http.dart' as http;

class FreeflowAi {
  static const _url = String.fromEnvironment('FREEFLOW_PREVIEW_AI_URL');
  static const _token = String.fromEnvironment('FREEFLOW_PREVIEW_AI_TOKEN');

  static bool get available => _url.isNotEmpty && _token.isNotEmpty;

  static Future<String> reply(String prompt, {String instructions = ''}) =>
      chat([
        if (instructions.trim().isNotEmpty)
          {'role': 'system', 'content': instructions},
        {'role': 'user', 'content': prompt},
      ]);

  static Future<String> chat(List<Map<String, String>> messages) async {
    if (!available) {
      throw StateError('Run the app in the Freeflow App AI web preview.');
    }
    final response = await http
        .post(
          Uri.parse(_url),
          headers: {
            'Authorization': 'Bearer $_token',
            'Content-Type': 'application/json',
          },
          body: jsonEncode({'messages': messages}),
        )
        .timeout(const Duration(minutes: 3));
    if (response.statusCode != 200) {
      var error = 'App AI returned HTTP ${response.statusCode}.';
      try {
        final data = jsonDecode(utf8.decode(response.bodyBytes));
        if (data is Map && data['error'] is String)
          error = data['error'] as String;
      } on FormatException {
        // Keep the HTTP message if the server response was not JSON.
      }
      throw StateError(error);
    }
    final data = jsonDecode(utf8.decode(response.bodyBytes)) as Map;
    final choices = data['choices'] as List;
    return (choices.first as Map)['message']['content'] as String;
  }
}
