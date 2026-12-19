import '../../core/json_helpers.dart';

class User {
  const User({required this.id, required this.email, required this.createdAt});

  final String id;
  final String email;
  final DateTime createdAt;

  factory User.fromJson(Map<String, dynamic> json) => User(
        id: requireString(json, 'id'),
        email: requireString(json, 'email'),
        createdAt: requireTimestamp(json, 'created_at'),
      );
}
